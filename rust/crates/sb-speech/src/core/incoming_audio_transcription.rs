//! `core/incoming-audio-transcription.ts`: voice attachments become the message's text.

use sb_contracts::agents::tools::tool_core_interface::ToolContext;
use sb_contracts::channels::channel_messages_interface::{
    Attachment, AttachmentType, IncomingMessage, limit_incoming_text,
};
use sb_js::json::{Object, Value};
use sb_js::{JsString, to_lower_case, trim, trim_units};
use sb_log::Meta;
use sb_net::utils::media_processor::{
    is_url_safe_to_fetch, normalize_mime_type, validate_magic_bytes, validate_media_attachment,
};
use sb_rt::{start, try_all};

use super::local_stt_engine::LocalSttEngine;
use crate::agents::tools::speech_to_text::{
    SpeechError, SpeechNet, SpeechToTextTool, logger, trim_value,
};

const GROQ_BASE_URL: &str = "https://api.groq.com/openai/v1";
const GROQ_WHISPER_MODEL: &str = "whisper-large-v3-turbo";

#[derive(Clone, Debug, PartialEq)]
pub struct IncomingAudioTranscriptionResult {
    pub message: IncomingMessage,
    pub should_drop: bool,
    pub user_warning: Option<String>,
}

/// What the original reaches by import and from the process.
#[derive(Clone)]
pub struct AudioServices {
    pub engine: LocalSttEngine,
    pub net: SpeechNet,
}

/// Voice message placeholder texts, lower-cased, in every supported language.
const VOICE_PLACEHOLDER_TEXTS: [&str; 10] = [
    "(voice message)",
    "[voice message]",
    "voice message",
    "(sesli mesaj)",
    "(mensaje de voz)",
    "(sprachnachricht)",
    "(음성 메시지)",
    "(message vocal)",
    "（语音消息）",
    "(音声メッセージ)",
];

fn trimmed(text: &JsString) -> JsString {
    JsString::from_units(trim_units(text.units()).to_vec())
}

fn is_voice_placeholder(text: &JsString) -> bool {
    let text = to_lower_case(trim(&text.to_string_lossy()));
    VOICE_PLACEHOLDER_TEXTS.contains(&text.as_str())
}

fn has_meaningful_text(text: &JsString) -> bool {
    let text = trimmed(text);
    !text.units().is_empty() && !is_voice_placeholder(&text)
}

fn format_transcript_block(
    attachment: &Attachment,
    transcript: JsString,
    total_count: usize,
) -> JsString {
    if total_count == 1 {
        return transcript;
    }
    let mut block = JsString::from(format!("{}:\n", attachment.name));
    block.push(&transcript);
    block
}

fn merge_transcript_into_text(text: &JsString, transcript: JsString) -> JsString {
    let mut out = trimmed(text);
    if out.units().is_empty() || is_voice_placeholder(&out) {
        return transcript;
    }
    out.push_str("\n\nVoice transcript:\n");
    out.push(&transcript);
    out
}

fn mime_of(attachment: &Attachment) -> String {
    normalize_mime_type(attachment.mime_type.as_deref()).unwrap_or_default()
}

fn named_meta(attachment: &Attachment, key: &str, value: impl Into<JsString>) -> Meta {
    let mut meta = Meta::new();
    meta.insert("name", attachment.name.as_str());
    meta.insert(key, value.into());
    meta
}

/// The API tool: `STT_PROVIDER` if set, else OpenAI, else Groq, else none.
fn resolve_speech_to_text_tool(services: &AudioServices) -> Option<SpeechToTextTool> {
    let var = |name| services.engine.env_var(name).filter(|v| !v.is_empty());
    let openai =
        || var("OPENAI_API_KEY").map(|key| SpeechToTextTool::new(services.net.clone(), key));
    let groq = || {
        var("GROQ_API_KEY").map(|key| {
            SpeechToTextTool::with_endpoint(
                services.net.clone(),
                key,
                GROQ_BASE_URL,
                GROQ_WHISPER_MODEL,
            )
        })
    };
    let explicit = var("STT_PROVIDER").map(|p| trim(&to_lower_case(&p)).to_owned());
    match explicit.as_deref() {
        Some("openai") => openai(),
        Some("groq") => groq(),
        _ => openai().or_else(groq),
    }
}

/// An attachment's MIME type and magic bytes.
fn validate_audio_attachment(attachment: &Attachment) -> Result<bool, SpeechError> {
    let Some(data) = &attachment.data else {
        return Ok(true);
    };
    let mime_type = mime_of(attachment);
    let logger = logger()?;

    let validation = validate_media_attachment(Some(&mime_type), Some(data.len() as f64), "audio");
    if !validation.valid {
        let reason = validation.reason.unwrap_or_default();
        let meta = named_meta(attachment, "reason", reason);
        logger.warn(
            "Skipping audio transcription: validation failure",
            Some(meta),
        )?;
        return Ok(false);
    }
    if !validate_magic_bytes(data, &mime_type)? {
        let meta = named_meta(attachment, "mimeType", mime_type);
        logger.warn(
            "Skipping audio transcription: magic-byte mismatch",
            Some(meta),
        )?;
        return Ok(false);
    }
    Ok(true)
}

async fn transcribe_with_local_engine(
    engine: LocalSttEngine,
    attachment: Attachment,
) -> Result<Option<JsString>, SpeechError> {
    let Some(data) = &attachment.data else {
        return Ok(None);
    };
    let (audio, mime_type) = (data.clone(), mime_of(&attachment));
    let text = start(async move { engine.transcribe_local(&audio, &mime_type).await }).await?;
    Ok(text.map(|t| trimmed(&t)).filter(|t| !t.units().is_empty()))
}

async fn transcribe_with_cloud_api(
    tool: SpeechToTextTool,
    attachment: Attachment,
    project_path: String,
) -> Result<Option<JsString>, SpeechError> {
    let present = |text: JsString| Some(text).filter(|t| !t.units().is_empty());
    if let Some(data) = &attachment.data {
        let audio = data.clone();
        let transcript = start(async move { tool.transcribe(&audio, None).await }).await?;
        return Ok(present(trim_value(&transcript, "transcript")?));
    }
    let Some(url) = attachment
        .url
        .as_deref()
        .filter(|url| !url.is_empty() && is_url_safe_to_fetch(url))
    else {
        return Ok(None);
    };

    let mut input = Object::new();
    input.insert("audio_url", url);
    let context = ToolContext {
        project_path: project_path.clone(),
        working_directory: project_path,
        read_only: true,
        ..ToolContext::default()
    };
    let executed = start(async move { tool.execute_value(&input, &context).await });
    let (content, is_error) = executed.await?;
    if is_error == Some(true) {
        let error = match content {
            Value::String(ref text) => text.clone(),
            _ => JsString::from(""),
        };
        let meta = named_meta(&attachment, "error", error);
        logger()?.warn("Cloud STT failed", Some(meta))?;
        return Ok(None);
    }
    Ok(present(trim_value(&content, "result.content")?))
}

/// One attachment: this machine first, then the API.
async fn transcribe_audio_attachment(
    engine: LocalSttEngine,
    cloud_tool: Option<SpeechToTextTool>,
    attachment: Attachment,
    project_path: String,
) -> Result<Option<JsString>, SpeechError> {
    if !validate_audio_attachment(&attachment)? {
        return Ok(None);
    }

    let mode = engine.stt_mode();

    if mode == "auto" || mode == "local" {
        let local = start(transcribe_with_local_engine(engine, attachment.clone())).await?;
        if local.is_some() {
            return Ok(local);
        }
    }

    if let Some(tool) = cloud_tool
        && (mode == "auto" || mode == "cloud")
    {
        let cloud = transcribe_with_cloud_api(tool, attachment.clone(), project_path);
        match start(cloud).await {
            Ok(text) => return Ok(text),
            Err(error) => {
                let meta = named_meta(&attachment, "error", error.message_js());
                logger()?.warn("Cloud STT threw", Some(meta))?;
            }
        }
    }

    Ok(None)
}

pub async fn transcribe_incoming_audio_message(
    services: AudioServices,
    mut msg: IncomingMessage,
    project_path: String,
) -> Result<IncomingAudioTranscriptionResult, SpeechError> {
    let unchanged = |message, should_drop, warning: Option<&str>| {
        Ok(IncomingAudioTranscriptionResult {
            message,
            should_drop,
            user_warning: warning.map(str::to_owned),
        })
    };
    let audio: Vec<Attachment> = msg
        .attachments
        .iter()
        .flatten()
        .filter(|a| a.r#type == AttachmentType::Audio)
        // No more than three a message.
        .take(3)
        .cloned()
        .collect();
    if audio.is_empty() {
        return unchanged(msg, false, None);
    }

    let has_text = has_meaningful_text(&msg.text);
    let mode = services.engine.stt_mode();

    if mode == "disabled" {
        let warning = (!has_text).then_some("Voice transcription is disabled (STT_MODE=disabled).");
        return unchanged(msg, !has_text, warning);
    }

    let cloud_tool = resolve_speech_to_text_tool(&services);

    let total = audio.len();
    let transcripts = audio
        .into_iter()
        .map(|attachment| {
            let engine = services.engine.clone();
            let tool = cloud_tool.clone();
            let project = project_path.clone();
            start(async move {
                let work = transcribe_audio_attachment(engine, tool, attachment.clone(), project);
                match start(work).await {
                    Ok(transcript) => Ok::<_, SpeechError>(
                        transcript.map(|t| format_transcript_block(&attachment, t, total)),
                    ),
                    Err(error) => {
                        let meta = named_meta(&attachment, "error", error.message_js());
                        logger()?.warn("Audio transcription threw", Some(meta))?;
                        Ok(None)
                    }
                }
            })
        })
        .collect();
    let transcripts = try_all(transcripts).await?;

    let mut successful = transcripts.into_iter().flatten();
    let Some(mut transcript) = successful.next() else {
        let warning = (!has_text).then_some(
            "Voice transcription is unavailable. Install @huggingface/transformers and FFmpeg \
             for local transcription, or set OPENAI_API_KEY / GROQ_API_KEY for cloud \
             transcription.",
        );
        return unchanged(msg, !has_text, warning);
    };
    for next in successful {
        transcript.push_str("\n\n");
        transcript.push(&next);
    }

    msg.text = limit_incoming_text(&merge_transcript_into_text(&msg.text, transcript));
    unchanged(msg, false, None)
}

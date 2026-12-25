//! The notice's words, in the languages the system speaks to the user.

use sb_js::{JsError, JsString};
use sb_security::security::prompt_injection::sanitize_prompt_injection;
use sb_values::supervisor::supervisor_feedback::SupervisorFeedbackLanguage as Language;

use crate::agents::autonomy::completion::evidence::last;
use crate::agents::autonomy::completion_review_answers::{AnswerKind, FailureAnswer};
use crate::agents::autonomy::review_text::{join_filled, js};
use crate::agents::autonomy::verifier_pipeline_project_checks::{
    ProjectCheckRecord, not_entered_as,
};

/// What the offer and the scans say.
#[derive(Clone, Copy, Debug)]
pub struct OfferedChecks<'a> {
    pub offered: usize,
    pub shell_offered: bool,
    pub scan: Option<&'a ProjectCheckRecord>,
    /// With a lease, the project root it was copied from; the sentence then names both trees.
    pub root_scan: Option<&'a ProjectCheckRecord>,
}

pub(super) fn nothing_in_english(offer: &OfferedChecks<'_>) -> String {
    let mut out = format!(
        "none of the {} available tools runs a build or a test",
        offer.offered
    );
    if offer.shell_offered
        && let Some(scan) = offer.scan
    {
        match offer.root_scan {
            Some(root) => out.push_str(&format!(
                ", and neither the run's workspace nor the project it was copied from holds anything a check could run on: in the workspace, {}; in the project, {}",
                tree_in_english(scan),
                tree_in_english(root)
            )),
            None => out.push_str(&format!(
                ", and the project holds nothing a check could run on: {}",
                tree_in_english(scan)
            )),
        }
    }
    out
}

fn nothing_in_turkish(offer: &OfferedChecks<'_>) -> String {
    let mut out = format!(
        "sunulan {} aracın hiçbiri derleme ya da test çalıştırmıyor",
        offer.offered
    );
    if offer.shell_offered
        && let Some(scan) = offer.scan
    {
        match offer.root_scan {
            Some(root) => out.push_str(&format!(
                " ve ne çalışmanın çalışma alanında ne de onun kopyalandığı projede bir denetimin üzerinde koşabileceği bir şey var: çalışma alanında {}; projede {}",
                tree_in_turkish(scan, "hiç dosya yok"),
                tree_in_turkish(root, "hiç dosya yok")
            )),
            None => out.push_str(&format!(
                " ve projede bir denetimin üzerinde koşabileceği hiçbir şey yok: {}",
                tree_in_turkish(scan, "projede hiç dosya yok")
            )),
        }
    }
    out
}

/// Sanitized, then cut: `clip(text, max)`.
fn clip(text: &JsString, max: i64) -> Result<JsString, JsError> {
    Ok(sanitize_prompt_injection(text.clone())?.slice(0, Some(max)))
}

/// 1 → "one directory", 3 → "3 directories".
fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("one {one}")
    } else {
        format!("{n} {many}")
    }
}

/// ".md", ".txt" → ".md or .txt"; three or more take commas before the last word.
fn list_of(items: &[String], word: &str) -> String {
    match items.split_last() {
        Some((last, before)) if !before.is_empty() => {
            format!("{} {word} {last}", before.join(", "))
        }
        _ => items.first().cloned().unwrap_or_default(),
    }
}

/// Why the scan did not read something, in each language.
fn not_read_as(path: &str, language: Language) -> &'static str {
    let kind = not_entered_as(path);
    match language {
        Language::En => match kind {
            "version control" => "version control",
            "lease bookkeeping" => "the workspace lease's own record",
            _ => "Strada.Brain's own store",
        },
        Language::Tr => match kind {
            "version control" => "sürüm denetimi",
            "lease bookkeeping" => "çalışma alanı kiralamasının kendi kaydı",
            _ => "Strada.Brain'in kendi deposu",
        },
    }
}

fn tree_in_english(scan: &ProjectCheckRecord) -> String {
    let dirs = count(scan.directories_read, "directory", "directories");
    let kinds = list_of(&scan.kinds_seen, "or");
    let mut out = match scan.files_read {
        0 => "it holds no file".to_owned(),
        1 => format!("its one file, in {dirs}, is a {kinds} file"),
        n => format!("its {n} files, in {dirs}, are all {kinds} files"),
    };
    out.push_str(&format!(
        " (the whole tree was read, up to {} entries and {} levels deep",
        scan.limits.entries, scan.limits.depth
    ));
    if !scan.not_entered.is_empty() {
        let skipped: Vec<String> = scan
            .not_entered
            .iter()
            .map(|p| format!("{p}, which is {}", not_read_as(p, Language::En)))
            .collect();
        out.push_str(&format!("; not read: {}", list_of(&skipped, "and")));
    }
    out.push(')');
    out
}

/// `empty` when it holds no file.
fn tree_in_turkish(scan: &ProjectCheckRecord, empty: &str) -> String {
    let dirs = scan.directories_read;
    let kinds = list_of(&scan.kinds_seen, "ya da");
    let mut out = match scan.files_read {
        0 => empty.to_owned(),
        1 => format!("{dirs} dizindeki tek dosya bir {kinds} dosyası"),
        n => format!("{dirs} dizindeki {n} dosyanın hepsi {kinds} dosyası"),
    };
    out.push_str(&format!(
        " (ağacın tamamı okundu, en çok {} girdi ve {} düzey derinliğe kadar",
        scan.limits.entries, scan.limits.depth
    ));
    if !scan.not_entered.is_empty() {
        let skipped: Vec<String> = scan
            .not_entered
            .iter()
            .map(|p| format!("{} olan {p}", not_read_as(p, Language::Tr)))
            .collect();
        out.push_str(&format!("; {} okunmadı)", list_of(&skipped, "ve")));
    } else {
        out.push(')');
    }
    out
}

/// One failure and what answered it, as recorded.
fn answer_sentence(answer: &FailureAnswer, language: Language) -> Result<JsString, JsError> {
    let tool = &answer.tool;
    let call = match answer.failed_target.as_ref().filter(|t| !t.is_empty()) {
        Some(target) => js!(tool, " ", clip(target, 120)?),
        None => tool.as_str().into(),
    };
    let error = clip(&answer.error, 160)?;
    let target = clip(&answer.answer_target.clone().unwrap_or_default(), 120)?;
    let blocked = || {
        clip(
            &answer.blocked_by.as_deref().unwrap_or_default().into(),
            120,
        )
    };
    Ok(match (answer.kind, language) {
        (AnswerKind::SamePath, Language::En) => {
            js!(
                call,
                " failed (",
                error,
                "), then ",
                tool,
                " wrote ",
                target,
                " again."
            )
        }
        (AnswerKind::SamePath, Language::Tr) => js!(
            call,
            " başarısız oldu (",
            error,
            "); ardından ",
            tool,
            " ",
            target,
            " yolunu yeniden yazdı."
        ),
        (AnswerKind::SameName, Language::En) => js!(
            call,
            " failed (",
            error,
            "): ",
            blocked()?,
            " is a file, so that path cannot exist. Then ",
            tool,
            " wrote ",
            target,
            ", the same file name in another directory."
        ),
        (AnswerKind::SameName, Language::Tr) => js!(
            call,
            " başarısız oldu (",
            error,
            "): ",
            blocked()?,
            " bir dosya, bu yüzden o yol var olamaz. Ardından ",
            tool,
            " aynı adlı dosyayı başka bir dizine yazdı: ",
            target,
            "."
        ),
        (AnswerKind::Rerun, Language::En) => js!(
            call,
            " failed (",
            error,
            "), then the same call, with the same input, succeeded."
        ),
        (AnswerKind::Rerun, Language::Tr) => js!(
            call,
            " başarısız oldu (",
            error,
            "); ardından aynı çağrı, aynı girdiyle, başarıyla koştu."
        ),
    })
}

/// What the user reads under the answer when the exit opens: each failed call, the call that
/// answered it, and why nothing here could check the result.
pub fn unverified_notice(
    answers: &[FailureAnswer],
    offer: &OfferedChecks<'_>,
    draft_claims_check: bool,
    language: Language,
) -> Result<JsString, JsError> {
    let shown = last(answers, 3);
    let earlier = answers.len() - shown.len();
    let mut parts: Vec<JsString> = vec![match language {
        Language::En => "Not verified:".into(),
        Language::Tr => "Doğrulanmadı:".into(),
    }];
    for answer in shown {
        parts.push(answer_sentence(answer, language)?);
    }
    if earlier > 0 {
        parts.push(match language {
            Language::En => js!(earlier, " earlier failed step(s) are not listed."),
            Language::Tr => js!("Daha önceki ", earlier, " başarısız adım listelenmedi."),
        });
    }
    parts.push(match language {
        Language::En => js!(
            "Nothing here could check the result: ",
            nothing_in_english(offer),
            "."
        ),
        Language::Tr => js!(
            "Sonucu burada hiçbir şey denetleyemedi: ",
            nothing_in_turkish(offer),
            "."
        ),
    });
    if draft_claims_check {
        parts.push(match language {
            Language::En => "The report above mentions a check, but no check ran in this run.".into(),
            Language::Tr => {
                "Yukarıdaki rapor bir denetimden söz ediyor, ama bu çalışmada hiçbir denetim koşmadı.".into()
            }
        });
    }
    Ok(join_filled(&parts, " "))
}

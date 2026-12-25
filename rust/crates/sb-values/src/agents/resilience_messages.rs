//! `agents/resilience-messages.ts`.

use sb_js::json::{Object, Value};
use sb_js::{DepthGuard, JsError, JsString, jsre, template_string};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageKey {
    ProviderSlow,
    ProviderFailing,
    ProviderBackoff,
    ProviderAskUser,
    ProviderAbort,
    ProviderQuota,
    TaskStuck,
    TokenBudgetExceeded,
    MaxStepsReached,
    CostBudgetExceeded,
}

impl MessageKey {
    pub const ALL: [MessageKey; 10] = [
        MessageKey::ProviderSlow,
        MessageKey::ProviderFailing,
        MessageKey::ProviderBackoff,
        MessageKey::ProviderAskUser,
        MessageKey::ProviderAbort,
        MessageKey::ProviderQuota,
        MessageKey::TaskStuck,
        MessageKey::TokenBudgetExceeded,
        MessageKey::MaxStepsReached,
        MessageKey::CostBudgetExceeded,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            MessageKey::ProviderSlow => "provider_slow",
            MessageKey::ProviderFailing => "provider_failing",
            MessageKey::ProviderBackoff => "provider_backoff",
            MessageKey::ProviderAskUser => "provider_ask_user",
            MessageKey::ProviderAbort => "provider_abort",
            MessageKey::ProviderQuota => "provider_quota",
            MessageKey::TaskStuck => "task_stuck",
            MessageKey::TokenBudgetExceeded => "token_budget_exceeded",
            MessageKey::MaxStepsReached => "max_steps_reached",
            MessageKey::CostBudgetExceeded => "cost_budget_exceeded",
        }
    }
}

/// Each locale's templates, in the order of [`MessageKey::ALL`].
const MESSAGES: [(&str, [&str; 10]); 8] = [
    (
        "en",
        [
            "The AI provider is experiencing delays. Retrying...",
            "The AI provider is not responding. Waiting {seconds}s before retry ({attempt}/{max}).",
            "Provider unreliable — backing off for {seconds}s before next attempt ({attempt}/{max}).",
            "The AI provider has been unreliable for this task. You can continue waiting, switch to a different provider, or cancel.",
            "Unable to complete this task — the AI provider is not responding. Please try again later or switch to a different provider.",
            "Stopped: {provider} has no quota left for this billing cycle. It said: {detail} This is not a failure of the work — nothing was wrong with the task. The run can continue once the quota refreshes, or immediately if you add a second provider to PROVIDER_CHAIN.",
            "I got stuck on this task after multiple approaches. I'll share what I tried and where I got blocked so we can move forward together.",
            "Token budget exceeded ({used}K / {budget}K input tokens). Use `/token -1` for unlimited.",
            "I've reached the maximum number of steps for this request. Please send a follow-up message to continue.",
            "Stopped: the daily or monthly spending limit has been reached. The AI provider did not fail — the run stopped before spending more. Raise the limit in the budget settings, or continue once the period resets.",
        ],
    ),
    (
        "tr",
        [
            "Yapay zeka sağlayıcısı gecikme yaşıyor. Yeniden deneniyor...",
            "Yapay zeka sağlayıcısı yanıt vermiyor. {seconds}s sonra tekrar denenecek ({attempt}/{max}).",
            "Sağlayıcı güvenilir değil — sonraki deneme için {seconds}s bekleniyor ({attempt}/{max}).",
            "Yapay zeka sağlayıcısı bu görev için güvenilir çalışmıyor. Beklemeye devam edebilir, farklı bir sağlayıcıya geçebilir veya görevi iptal edebilirsiniz.",
            "Bu görev tamamlanamadı — yapay zeka sağlayıcısı yanıt vermiyor. Lütfen daha sonra tekrar deneyin veya farklı bir sağlayıcı kullanın.",
            "Durduruldu: {provider} sağlayıcısının bu fatura döneminde kotası kalmadı. Söylediği: {detail} Bu işin başarısızlığı değil — görevde yanlış bir şey yoktu. Kota yenilenince koşu devam edebilir, ya da PROVIDER_CHAIN'e ikinci bir sağlayıcı eklerseniz hemen.",
            "Bu görevde birden fazla yaklaşım denedikten sonra takıldım. Neler denediğimi ve nerede tıkandığımı paylaşacağım, böylece birlikte ilerleyebiliriz.",
            "Token bütçesi aşıldı ({used}K / {budget}K input token). Sınırsız için `/token -1` kullan.",
            "Bu istek için maksimum adım sayısına ulaştım. Devam etmek için lütfen bir takip mesajı gönderin.",
            "Durduruldu: günlük veya aylık harcama sınırına ulaşıldı. Yapay zeka sağlayıcısı hata vermedi — koşu daha fazla harcamadan önce durdu. Bütçe ayarlarından sınırı yükseltin ya da dönem yenilenince devam edin.",
        ],
    ),
    (
        "ja",
        [
            "AIプロバイダーに遅延が発生しています。再試行中...",
            "AIプロバイダーが応答していません。{seconds}秒後に再試行します ({attempt}/{max})。",
            "プロバイダーが不安定です — 次の試行まで{seconds}秒待機中 ({attempt}/{max})。",
            "AIプロバイダーがこのタスクで不安定な状態が続いています。待機を続けるか、別のプロバイダーに切り替えるか、タスクをキャンセルできます。",
            "このタスクを完了できませんでした — AIプロバイダーが応答していません。後でもう一度お試しいただくか、別のプロバイダーをご利用ください。",
            "停止しました: {provider} は今回の請求サイクルのクォータを使い切りました。応答: {detail} これは作業の失敗ではありません — タスクに問題はありませんでした。クォータが更新されれば再開できます。PROVIDER_CHAIN に2つ目のプロバイダーを追加すればすぐに続行できます。",
            "複数のアプローチを試みましたが、このタスクで行き詰まりました。試したことと問題点を共有しますので、一緒に進めましょう。",
            "トークン予算を超過しました（{used}K / {budget}K入力トークン）。無制限には `/token -1` を使用。",
            "このリクエストの最大ステップ数に達しました。続行するにはフォローアップメッセージを送信してください。",
            "停止しました: 日次または月次の支出上限に達しました。AIプロバイダーの障害ではありません — これ以上支出しないよう実行を止めました。予算設定で上限を引き上げるか、期間がリセットされてから続行してください。",
        ],
    ),
    (
        "ko",
        [
            "AI 제공업체에서 지연이 발생하고 있습니다. 재시도 중...",
            "AI 제공업체가 응답하지 않습니다. {seconds}초 후 재시도합니다 ({attempt}/{max}).",
            "제공업체가 불안정합니다 — 다음 시도까지 {seconds}초 대기 중 ({attempt}/{max}).",
            "AI 제공업체가 이 작업에 대해 불안정한 상태입니다. 계속 대기하거나, 다른 제공업체로 전환하거나, 작업을 취소할 수 있습니다.",
            "이 작업을 완료할 수 없습니다 — AI 제공업체가 응답하지 않습니다. 나중에 다시 시도하거나 다른 제공업체를 사용해 주세요.",
            "중단됨: {provider}의 이번 청구 주기 할당량이 모두 소진되었습니다. 응답: {detail} 작업이 실패한 것이 아닙니다 — 과제 자체에는 문제가 없었습니다. 할당량이 갱신되면 계속할 수 있고, PROVIDER_CHAIN에 두 번째 제공업체를 추가하면 즉시 가능합니다.",
            "여러 접근 방식을 시도했지만 이 작업에서 막혔습니다. 시도한 내용과 문제점을 공유하여 함께 진행하겠습니다.",
            "토큰 예산 초과 ({used}K / {budget}K 입력 토큰). 무제한은 `/token -1` 사용.",
            "이 요청의 최대 단계 수에 도달했습니다. 계속하려면 후속 메시지를 보내주세요.",
            "중단됨: 일간 또는 월간 지출 한도에 도달했습니다. AI 제공업체 장애가 아닙니다 — 더 지출하기 전에 실행을 멈췄습니다. 예산 설정에서 한도를 올리거나 기간이 초기화된 후 계속하세요.",
        ],
    ),
    (
        "zh",
        [
            "AI提供商正在经历延迟。正在重试...",
            "AI提供商未响应。将在{seconds}秒后重试 ({attempt}/{max})。",
            "提供商不稳定 — 等待{seconds}秒后进行下一次尝试 ({attempt}/{max})。",
            "AI提供商在此任务中一直不稳定。您可以继续等待、切换到其他提供商或取消任务。",
            "无法完成此任务 — AI提供商未响应。请稍后再试或使用其他提供商。",
            "已停止：{provider} 在本计费周期内的配额已用尽。它的回复：{detail} 这不是工作的失败——任务本身没有问题。配额刷新后即可继续，或在 PROVIDER_CHAIN 中添加第二个提供商后立即继续。",
            "尝试了多种方法后，我在这个任务上遇到了困难。我会分享我尝试的内容和遇到的问题，以便我们一起推进。",
            "令牌预算已超出（{used}K / {budget}K输入令牌）。无限制请使用 `/token -1`。",
            "已达到此请求的最大步骤数。请发送后续消息以继续。",
            "已停止：已达到每日或每月的支出上限。这不是AI提供商的故障——运行在继续花费之前停止了。请在预算设置中提高上限，或在周期重置后继续。",
        ],
    ),
    (
        "de",
        [
            "Der KI-Anbieter hat Verzögerungen. Wird erneut versucht...",
            "Der KI-Anbieter antwortet nicht. Erneuter Versuch in {seconds}s ({attempt}/{max}).",
            "Anbieter unzuverlässig — Wartezeit von {seconds}s vor dem nächsten Versuch ({attempt}/{max}).",
            "Der KI-Anbieter war für diese Aufgabe unzuverlässig. Sie können weiter warten, zu einem anderen Anbieter wechseln oder die Aufgabe abbrechen.",
            "Diese Aufgabe konnte nicht abgeschlossen werden — der KI-Anbieter antwortet nicht. Bitte versuchen Sie es später erneut oder verwenden Sie einen anderen Anbieter.",
            "Gestoppt: {provider} hat in diesem Abrechnungszeitraum kein Kontingent mehr. Die Antwort lautete: {detail} Das ist kein Fehlschlag der Arbeit — an der Aufgabe war nichts falsch. Der Lauf kann fortgesetzt werden, sobald das Kontingent erneuert wird, oder sofort mit einem zweiten Anbieter in PROVIDER_CHAIN.",
            "Nach mehreren Ansätzen bin ich bei dieser Aufgabe nicht weitergekommen. Ich teile mit, was ich versucht habe und wo ich steckengeblieben bin, damit wir gemeinsam vorankommen.",
            "Token-Budget überschritten ({used}K / {budget}K Eingabe-Token). Für unbegrenzt `/token -1` verwenden.",
            "Ich habe die maximale Anzahl an Schritten für diese Anfrage erreicht. Bitte senden Sie eine Folgenachricht, um fortzufahren.",
            "Gestoppt: Das tägliche oder monatliche Ausgabenlimit ist erreicht. Der KI-Anbieter ist nicht ausgefallen — der Lauf wurde angehalten, bevor mehr ausgegeben wurde. Erhöhen Sie das Limit in den Budget-Einstellungen oder fahren Sie fort, sobald der Zeitraum zurückgesetzt ist.",
        ],
    ),
    (
        "es",
        [
            "El proveedor de IA está experimentando retrasos. Reintentando...",
            "El proveedor de IA no responde. Reintentando en {seconds}s ({attempt}/{max}).",
            "Proveedor inestable — esperando {seconds}s antes del próximo intento ({attempt}/{max}).",
            "El proveedor de IA ha sido inestable para esta tarea. Puede seguir esperando, cambiar a otro proveedor o cancelar la tarea.",
            "No se pudo completar esta tarea — el proveedor de IA no responde. Inténtelo de nuevo más tarde o use otro proveedor.",
            "Detenido: {provider} no tiene cuota disponible en este ciclo de facturación. Respondió: {detail} Esto no es un fallo del trabajo — la tarea no tenía nada malo. La ejecución puede continuar cuando se renueve la cuota, o de inmediato si añades un segundo proveedor a PROVIDER_CHAIN.",
            "Me quedé atascado en esta tarea después de varios intentos. Compartiré lo que probé y dónde me bloqueé para que podamos avanzar juntos.",
            "Presupuesto de tokens excedido ({used}K / {budget}K tokens de entrada). Para ilimitado use `/token -1`.",
            "He alcanzado el número máximo de pasos para esta solicitud. Por favor, envíe un mensaje de seguimiento para continuar.",
            "Detenido: se alcanzó el límite de gasto diario o mensual. El proveedor de IA no falló — la ejecución se detuvo antes de gastar más. Aumente el límite en la configuración del presupuesto o continúe cuando se reinicie el período.",
        ],
    ),
    (
        "fr",
        [
            "Le fournisseur d'IA subit des retards. Nouvelle tentative...",
            "Le fournisseur d'IA ne répond pas. Nouvelle tentative dans {seconds}s ({attempt}/{max}).",
            "Fournisseur instable — attente de {seconds}s avant la prochaine tentative ({attempt}/{max}).",
            "Le fournisseur d'IA a été instable pour cette tâche. Vous pouvez continuer à attendre, passer à un autre fournisseur ou annuler la tâche.",
            "Impossible de terminer cette tâche — le fournisseur d'IA ne répond pas. Veuillez réessayer plus tard ou utiliser un autre fournisseur.",
            "Arrêté : {provider} n'a plus de quota pour ce cycle de facturation. Sa réponse : {detail} Ce n'est pas un échec du travail — la tâche n'avait rien d'incorrect. L'exécution peut reprendre au renouvellement du quota, ou immédiatement avec un second fournisseur dans PROVIDER_CHAIN.",
            "Je suis resté bloqué sur cette tâche après plusieurs approches. Je vais partager ce que j'ai essayé et où je me suis bloqué afin que nous puissions avancer ensemble.",
            "Budget de tokens dépassé ({used}K / {budget}K tokens d'entrée). Pour illimité utilisez `/token -1`.",
            "J'ai atteint le nombre maximum d'étapes pour cette demande. Veuillez envoyer un message de suivi pour continuer.",
            "Arrêté : la limite de dépenses quotidienne ou mensuelle est atteinte. Le fournisseur d'IA n'est pas en panne — l'exécution s'est arrêtée avant de dépenser davantage. Augmentez la limite dans les paramètres de budget ou reprenez lorsque la période sera réinitialisée.",
        ],
    ),
];

fn template((_, messages): &(&str, [&'static str; 10]), key: MessageKey) -> &'static str {
    // The array is in the order of the enum.
    messages.get(key as usize).copied().unwrap_or_default()
}

/// `renderingsOf`: every locale's raw template for `key`, `{param}` placeholders unfilled.
pub fn renderings_of(key: MessageKey) -> Vec<&'static str> {
    MESSAGES
        .iter()
        .map(|locale| template(locale, key))
        .collect()
}

/// `getResilienceMessage`. `params` holds strings and numbers.
///
/// # Errors
///
/// The `SyntaxError` of `new RegExp` for a parameter name that makes no pattern.
pub fn get_resilience_message(
    key: MessageKey,
    language: &str,
    params: Option<&Object>,
) -> Result<JsString, JsError> {
    let lang: Vec<u16> = language.to_lowercase().encode_utf16().take(2).collect();
    let locale = MESSAGES
        .iter()
        .find(|(name, _)| name.encode_utf16().eq(lang.iter().copied()))
        .unwrap_or(&MESSAGES[0]);
    let mut message: Vec<u16> = template(locale, key).encode_utf16().collect();
    if let Some(params) = params {
        for (name, value) in params.iter() {
            let mut source: Vec<u16> = "\\{".encode_utf16().collect();
            source.extend_from_slice(name.units());
            source.extend("\\}".encode_utf16());
            let mut re = jsre::RegExp::new(&source, "g")?;
            let replacement = match value {
                Value::String(text) => text.clone(),
                other => JsString::from(template_string(other, &mut DepthGuard::new(1000))?),
            };
            message = jsre::try_replace(&message, &mut re, replacement.units())?;
        }
    }
    Ok(JsString::from_units(message))
}

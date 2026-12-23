/**
 * Replaying a checkpoint by hand (`/retry`, `/continue`, a plain "continue"):
 * what the chat is told, and whether the replay may run at all.
 */

export function formatCheckpointStage(stage: string): string {
  switch (stage) {
    case "budget_exceeded":
      return "Budget exceeded (bütçe aşıldı)";
    case "provider_failed":
      return "Provider failed (sağlayıcı hatası)";
    case "manual_pause":
      return "Manual pause (manuel duraklatma)";
    default:
      return stage;
  }
}

/**
 * Map an orchestrator resume-failure reason to a user-facing bilingual
 * (TR + EN) message. Keeps internal state names (e.g. `resume_in_flight`,
 * `chat_mismatch`) out of portal UI — they are engineering artefacts, not
 * anything the end user can action on.
 *
 * Unknown reasons fall through to a generic label so a future internal
 * reason cannot silently regress UX.
 */
export function describeResumeFailure(reason: string | undefined): string {
  switch (reason) {
    case "resume_in_flight":
      return "Another resume is already in progress — please wait a moment. / Başka bir devam işlemi sürüyor — lütfen biraz bekleyin.";
    case "not_found":
      return "No pending checkpoint found. Use /tasks to see recent activity. / Bekleyen checkpoint bulunamadı. Son aktivite için /tasks kullanın.";
    case "chat_mismatch":
      return "Checkpoint belongs to a different chat. / Checkpoint farklı bir sohbete ait.";
    case "user_mismatch":
      return "Checkpoint belongs to a different user. / Checkpoint farklı bir kullanıcıya ait.";
    case "empty_last_user_message":
      return "Checkpoint has no message to replay. / Checkpoint tekrar oynatılacak bir mesaj içermiyor.";
    case "no_store":
      return "Checkpoint store is not available in this runtime. / Bu çalışma sürecinde checkpoint deposu etkin değil.";
    case undefined:
    case "":
      return "Failed to resume checkpoint (unknown reason). / Checkpoint devam ettirilemedi (bilinmeyen sebep).";
    default:
      // Unknown/generic: do NOT leak the raw reason token to the UI.
      return "Failed to resume checkpoint. Please try again. / Checkpoint devam ettirilemedi. Lütfen tekrar deneyin.";
  }
}

export function truncate(s: string, max: number): string {
  if (!s) return "";
  if (s.length <= max) return s;
  return `${s.slice(0, max - 3)}...`;
}

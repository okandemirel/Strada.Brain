/**
 * Whether a message is nothing but a request to go on.
 *
 * Recovery words turn up in new requests too ("add a Continue button"), and a
 * negation reverses them ("do not continue"). A message is only taken as
 * recovery when every word of it belongs to a recovery phrase, a budget remark
 * or the politeness around them; anything else is its own request.
 */

/** Words that may surround a recovery phrase without making it something new. */
const AROUND: readonly string[] = [
  "please", "pls", "ok", "okay", "yes", "now", "then", "so", "and", "it", "that", "again",
  "the", "the task", "the last task", "with it", "i", "i've", "i have", "my", "to", "is", "of",
  "where you left off", "from where you left off", "where we left off", "from where we left off", "you left off",
  "can you", "could you", "would you", "just", "thanks", "thank you", "right now", "go ahead",
  "lütfen", "tamam", "evet", "hadi", "haydi", "hemen", "şimdi", "artık", "bir daha", "mi", "mı", "için", "ve",
  // The polite plural of "tekrar dene".
  "tekrar deneyin",
];

const MAX_WORDS = 16;
const NUMBER = /^\d+(k|m)?$/;

/** Lowercase without diacritics, so "DEVAM EDELİM" and "butce" read like their phrases. */
function words(text: string): string[] {
  return text
    .toLowerCase()
    .normalize("NFD")
    .replace(/\p{M}/gu, "")
    .replace(/ı/g, "i")
    .replace(/’/g, "'")
    .split(/[^\p{L}\p{N}']+/u)
    .filter(Boolean);
}

/** True when the whole message is made of the given phrases, filler and numbers. */
export function isBareRecoveryMessage(message: string, phrases: readonly string[]): boolean {
  const said = words(message);
  if (said.length === 0 || said.length > MAX_WORDS) return false;
  const known = [...phrases, ...AROUND].map(words);
  const reachable = [true];
  for (let at = 0; at < said.length; at++) {
    if (!reachable[at]) continue;
    if (NUMBER.test(said[at]!)) reachable[at + 1] = true;
    for (const phrase of known) {
      if (phrase.length > 0 && phrase.every((word, i) => said[at + i] === word)) reachable[at + phrase.length] = true;
    }
  }
  return reachable[said.length] === true;
}

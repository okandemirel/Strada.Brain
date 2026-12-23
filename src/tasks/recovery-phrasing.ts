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
  // Acknowledgements.
  "sure", "great", "alright", "all right", "perfect", "cool", "nice", "good", "yeah", "yep", "go on",
  "let's", "lets", "you can", "peki", "harika", "süper", "güzel", "olur", "tamamdır", "bakalım",
  // The work already under way, named.
  "working", "working on it", "working on that", "working on the task", "on it", "on that", "on the task",
  "with the task", "with that", "the work", "with the work", "the job", "with the job", "the previous task", "with the previous task",
  "where you stopped", "from where you stopped", "where we stopped", "from where we stopped",
  "where it stopped", "from where it stopped",
  "göreve", "işe", "çalışmaya", "durduğun yerden", "durduğumuz yerden", "kaldığı yerden",
];

// A report of what was repaired ("I added credits", "anahtarı düzelttim") says
// why the run can go on now. First person past and a closed set of things a run
// stops on: repairs to the project's own code are requests.
const REPAIRS: readonly RegExp[] = [
  /(?<= |^)(?:(?:i|we|i've|we've|i have|we have) )?(?:added|fixed|updated|renewed|replaced|changed|increased|raised|restored|refilled|reset|resolved|sorted out|topped up|paid for)(?: (?:the|my|our|a|an|some|more|new))* (?:api key|api keys|key|keys|credit|credits|quota|balance|billing|budget|limit|token limit|token|tokens|subscription|connection|network|internet)(?= |$)/gu,
  /(?<= |^)(?:api )?(?:anahtar|kredi|bakiye|kota|butce|limit|token|baglanti|internet|abonelik|abonelig)[a-z]*(?: (?:limitini|anahtarini))?(?: (?:yeni|biraz|daha))* (?:duzelttim|yukledim|ekledim|yeniledim|artirdim|yukselttim|guncelledim|degistirdim|actim|hallettim|cozdum)(?= |$)/gu,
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
    .replace(/artt(?=i)/g, "art") // "artırdım" and "arttırdım" are both written
    .replace(/’/g, "'")
    .split(/[^\p{L}\p{N}']+/u)
    .filter(Boolean);
}

/** The message's words with every report of a repair taken out. */
function withoutRepairs(said: readonly string[]): string[] {
  return REPAIRS.reduce((text, remark) => text.replace(remark, " "), said.join(" ")).split(" ").filter(Boolean);
}

/** True when the message reports that what stopped the run was repaired. */
export function reportsRepair(message: string): boolean {
  const said = words(message);
  return withoutRepairs(said).length < said.length;
}

/** True when the whole message is made of the given phrases, filler, repair reports and numbers. */
export function isBareRecoveryMessage(message: string, phrases: readonly string[]): boolean {
  const all = words(message);
  if (all.length === 0 || all.length > MAX_WORDS) return false;
  const said = withoutRepairs(all);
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

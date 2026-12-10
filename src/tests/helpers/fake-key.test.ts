/**
 * fakeKey() hands every converted test exactly the bytes its old plain-text
 * constant held, so no sanitizer assertion had to change.
 *
 * Each row is one key a test file spelled out on main 74038261, now built by
 * fakeKey() from the same two parts the test uses, with the sha256 of the old
 * constant: the digest, not the constant, so this file holds no text that
 * matches a provider key pattern either (docs/contracts/provider-key-literals.md).
 */
import { createHash } from "node:crypto";
import { describe, expect, it } from "vitest";
import { fakeKey } from "./fake-key.js";

const sha256 = (text: string): string => createHash("sha256").update(text, "utf8").digest("hex");

/** [fakeKey(prefix, body), sha256 of the constant it replaced]. */
const REPLACED: ReadonlyArray<readonly [string, string]> = [
  [fakeKey("sk-", "secret-secret-secret"), "3bea1f8bf8f9322e11b39bddc93c4089ed6a2379c044a33e30f82f5eac8a2a0d"],
  [fakeKey("sk-", "abcdefghijklmnopqrstuvwx"), "3631b5f17840df1cb0575b3708c982cf0ad5f89a00a1b1af1dcdf21f75b9a1cf"],
  [fakeKey("sk-proj-", "4fK9xQ2mZ7pL1vB8nR3tY6wE0aS5dG"), "781a808086da57470d61060b909f8dae115bc088c6f42b137ca8f715c6b39e99"],
  [fakeKey("sk-ant-api03-", "abcdefghijklmnopqrstuvwxyz0123"), "da3938fb9750bab76baac2ea4dddaace703f34c78ada9e3998dcde979147d346"],
  [fakeKey("sk-ant-oat01-", "subscription"), "fb978f8dfe6384572943ca3e84c8eed75c40c09f5d7221a2a4d45197394ea7e6"],
  [fakeKey("sk-", "abcdefghijklmnopqrstuvwxyz0123456789ABCD"), "df8c313ae30b25428db8112999ce0b17815698380b716160fb7724e9a8a450d9"],
  [fakeKey("sk-", "abcdefghijklmnopqrstuvwxyz"), "693f5072f49dad8d5fac77242b0ef1cad8c3b74d7b93cd9f4a54b64937efe0a3"],
  [fakeKey("sk-", "abcdefghijklmnopqrstuvwxyz0123456789"), "afaf100c7727bd97c0b2a43f75070094df8e8db1842e12423a624b14a796f429"],
  [fakeKey("sk-ant-api03-", "SECRETSECRETSECRETSECRET"), "8378df1c2c9591eb64c89b1de4cb2ea2bca3e0b47c28796ba3a5891af0e660eb"],
  [fakeKey("EAA", "AAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW"), "77145bc5fa205d139595824a828b69a98c905bb2aeaf48c502dd6dab8b6620d7"],
  [fakeKey("xoxb-", "test-token"), "717f1f393204cfc6621c042434b1ae253ee6c66f3e9b31ceb48366d60458f3e2"],
  [fakeKey("sk-ant-api03-", "CANARYSECRETVALUE1234567890abcdefXYZ"), "16964516171c95d40e5fca04ba81f5f32a58c2a6c0a31d042966a36bca81fd16"],
  [fakeKey("sk-", "secret-token-should-never-leak"), "77ddc7a151324efbcc8bb264c8245bf2944a341c53bef7a3f9aaa44c8f2877a4"],
  [fakeKey("sk-proj-", "openai-embed-key"), "f65979ed7967c7f319a0415a0402df13f9292737cb69a3750ce7becc012f9a04"],
  [fakeKey("sk-", "test-key-000000000000000000000000000000000000000000000000"), "7c56e5091cbac3fb71f88a898bff270293dbd7b880903c125de81bf04147b2d1"],
  [fakeKey("sk-proj-", "abc123DEF456ghi789JKL012mno345PQR678stu901VWX234"), "aa78701903ab4aab8048d84b4c31057853e838af600f75a8d42a22613441b23b"],
  [fakeKey("ghp_", "abcdefghijklmnopqrstuvwxyz123456"), "ae8754608195aafb81001fbdb911f6019eb8b13fa6e5ef7229ea71b0b9a7f976"],
  [fakeKey("sk-proj-", "doubleCheckABC123DEF456ghi789JKL012mno345PQR678stu"), "13c52d22be863faa3a910a131d76cbaa3c57d35fee33354eff12d37bf7848ee8"],
  [fakeKey("sk-", "abcdefghijklmnopqrstuvwxyz1234567890"), "c363c84107e7366590728f1a3570e8311d6fe1df1912d9f07ad3afb2eaff8979"],
  [fakeKey("sk-", "9f1c0e7a4b6d2385wxyz"), "c3f694cb2c71e42431dd0ae9a256ae1f65418e57ef14411f612aecd9bacde402"],
  [fakeKey("sk-", "2b4261e9f03c17f4abcdefgh"), "525cbc59677aa7f56fada291792fc882ff0aa78b77e16d92ac88b623ab79524c"],
  [fakeKey("N", "zAwMDAwMDAwMDAwMDAwMDAwN2FiY2Rl.ZZZZZZ.xxxxxxxxxxxxxxxxxxxx"), "ae01c9e3af5255a9e7db0c2191f82e6c91987f81b0a24be6a46085eb8653bf25"],
  [fakeKey("sk-", "abcdefghijklmnopqrstuvwxyz123456"), "82be8a4d9cdebab78235e6d0618fdea34065fcb6f498073283ff4ec7376e551a"],
  [fakeKey("sk-proj-", "abcdefghijklmnopqrstuvwxyz123456789"), "f16d6ac4ea0df4ad892b021e6b590199b40e14ac5f07da84f94a2a4a60dac1c0"],
  [fakeKey("sk-", "zyxwvutsrqponmlkjihgfedcba654321"), "ace0895d6f85d30f547cb13e6c8fc8d646bc4bc40b15eec8f109c6fdae459850"],
  [fakeKey("gho_", "abcdefghijklmnopqrstuvwxyz123456"), "e05e46768f0eb7513173c354fc22fccb443400c52c923cabc18914942edb509a"],
  [fakeKey("github_pat_", "abcdefghijklmnopqrstuvwxyz_123456789abcdefghijklmnopqrstuvwxyz"), "5e99ed04c34468f30fbe4ed96e94bc44f921ece2fd452ca08e4aff111ccac0de"],
  [fakeKey("xoxb-", "fake-token-for-test"), "648b0b1029c0406ef29e7dcd673df44715bd3b8cbb545f4cea52fea485d3a902"],
  [fakeKey("xoxp-", "fake-token-for-test"), "2cb1900d2b4ed7228be0ce4ce6d568473a9643a3594e391893d9a4890eba9638"],
  [fakeKey("https://hooks.slack.com/services/", "TFAKE/BFAKE/XXXXXXXXXXXX"), "fb84bac0114e5449ffb8e0dd5e0cd7dbfe48b23688947bcce423af45d8e87e20"],
  [fakeKey("AKIA", "IOSFODNN7EXAMPLE"), "1a5d44a2dca19669d72edf4c4f1c27c4c1ca4b4408fbb17f6ce4ad452d78ddb3"],
  [fakeKey("1234567890:", "ABCdefGHIjklMNOpqrsTUVwxyz12345"), "69c20170506b7fb5352dfb15cf26043b56c8c3a13c7aceb710f42da55b112147"],
  [fakeKey("xoxb-", "1234567890"), "2b7631697dda371dd778a9f0c08ae9feef1cd766814faa34f648cddeace93553"],
  [fakeKey("sk-", "abc123def456ghi789jkl012mno345pqr678stu"), "bdb7446555cb8519a47f611e7ce8df6c9e1910130767ff0d2cf4e84246b0f0de"],
  [fakeKey("ghp_", "xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx"), "46eb12352e801d0b8907174aa272b0d9d4a414fef2e1c8be66ceab11910d7fd0"],
  [fakeKey("sk-", "abcdefghijklmnopqrstuvwxyz999"), "d491d9fe158a6592fd9bfb9f2f2833971567b64eeff42fb75972bc08ea988260"],
  [fakeKey("sk-", "abcdefghijklmnopqrstuvwxyz1234"), "45c6f81ba5cb10c42bd17bd3c0cfa7ac0cdb23479c023947de50134edf21dbec"],
  [fakeKey("sk-", "FAKE-SECRET-VALUE-5678"), "3c6e4b3183c9571b9d2b47f6dca826110c9fd29dbcea12480bbc8035cfcac46c"],
  [fakeKey("sk-ant-", "abcdefghijklmnop"), "e4632ced832f081be3450a386bf0e59cafd5c338e5da2e667f5c8bd82d2f7fea"],
  [fakeKey("sk-", "abcdef0123456789abcdef0123"), "c37d660d9ef40a537253fbd6822d5f6e820fefc604aa5080cc95b6d51220ecca"],
];

describe("fakeKey", () => {
  it("joins its parts and adds, trims or encodes nothing", () => {
    expect(fakeKey("ab-", "cd")).toBe("ab-cd");
    expect(fakeKey("", "")).toBe("");
    expect(fakeKey("x-", " y\n")).toBe("x- y\n");
  });

  it("gives every converted test the bytes of the constant it replaced", () => {
    expect(REPLACED).toHaveLength(40);
    const differing = REPLACED.filter(([built, digest]) => sha256(built) !== digest).map(([built]) => built.slice(0, 6));
    expect(differing).toEqual([]);
  });
});

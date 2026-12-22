/**
 * The token stream the deep C# parser reads: comments, preprocessor lines and
 * the insides of string literals are out of the way by the time it sees it.
 */

export type TokenKind =
  | "keyword"
  | "identifier"
  | "lbrace"
  | "rbrace"
  | "lparen"
  | "rparen"
  | "lbracket"
  | "rbracket"
  | "lt"
  | "gt"
  | "semicolon"
  | "colon"
  | "comma"
  | "dot"
  | "equals"
  | "arrow"    // =>
  | "question"
  | "string"
  | "number"
  | "operator"
  | "eof";

export interface Token {
  kind: TokenKind;
  value: string;
  line: number;
  col: number;
}

// ═══════════════════════════════════════════
// C# keywords for classification
// ═══════════════════════════════════════════

const CS_KEYWORDS = new Set([
  "abstract", "as", "base", "bool", "break", "byte", "case", "catch",
  "char", "checked", "class", "const", "continue", "decimal", "default",
  "delegate", "do", "double", "else", "enum", "event", "explicit",
  "extern", "false", "finally", "fixed", "float", "for", "foreach",
  "goto", "if", "implicit", "in", "int", "interface", "internal", "is",
  "lock", "long", "namespace", "new", "null", "object", "operator",
  "out", "override", "params", "partial", "private", "protected",
  "public", "readonly", "ref", "return", "sbyte", "sealed", "short",
  "sizeof", "stackalloc", "static", "string", "struct", "switch",
  "this", "throw", "true", "try", "typeof", "uint", "ulong",
  "unchecked", "unsafe", "ushort", "using", "var", "virtual", "void",
  "volatile", "where", "while", "yield", "async", "await", "record",
]);

// ═══════════════════════════════════════════
// Tokenizer
// ═══════════════════════════════════════════

export function tokenize(source: string): Token[] {
  const tokens: Token[] = [];
  let i = 0;
  let line = 1;
  let col = 1;

  while (i < source.length) {
    const ch = source[i]!;

    // Whitespace
    if (ch === " " || ch === "\t" || ch === "\r") {
      i++;
      col++;
      continue;
    }
    if (ch === "\n") {
      i++;
      line++;
      col = 1;
      continue;
    }

    // Single-line comment
    if (ch === "/" && source[i + 1] === "/") {
      while (i < source.length && source[i] !== "\n") i++;
      continue;
    }

    // Multi-line comment
    if (ch === "/" && source[i + 1] === "*") {
      i += 2;
      col += 2;
      while (i < source.length) {
        if (source[i] === "*" && source[i + 1] === "/") {
          i += 2;
          col += 2;
          break;
        }
        if (source[i] === "\n") { line++; col = 1; } else { col++; }
        i++;
      }
      continue;
    }

    // String literals (basic: skip to avoid false keywords inside strings)
    if (ch === '"') {
      const startLine = line;
      const startCol = col;
      i++;
      col++;
      // Handle verbatim string @""
      const isVerbatim = i >= 2 && source[i - 2] === "@";

      let str = '"';
      while (i < source.length) {
        const sc = source[i]!;
        if (sc === "\\") {
          // Escape: skip next char (unless verbatim)
          if (!isVerbatim) {
            str += sc + (source[i + 1] ?? "");
            i += 2;
            col += 2;
            continue;
          }
        }
        if (sc === '"') {
          if (isVerbatim && source[i + 1] === '"') {
            // Verbatim escaped quote
            str += '""';
            i += 2;
            col += 2;
            continue;
          }
          str += '"';
          i++;
          col++;
          break;
        }
        if (sc === "\n") { line++; col = 1; } else { col++; }
        str += sc;
        i++;
      }
      tokens.push({ kind: "string", value: str, line: startLine, col: startCol });
      continue;
    }

    // Character literal
    if (ch === "'") {
      const startLine = line;
      const startCol = col;
      i++;
      col++;
      let str = "'";
      while (i < source.length && source[i] !== "'") {
        if (source[i] === "\\") {
          str += source[i]! + (source[i + 1] ?? "");
          i += 2;
          col += 2;
          continue;
        }
        str += source[i];
        i++;
        col++;
      }
      if (i < source.length) { str += "'"; i++; col++; }
      tokens.push({ kind: "string", value: str, line: startLine, col: startCol });
      continue;
    }

    // Preprocessor directives: skip entire line
    if (ch === "#") {
      while (i < source.length && source[i] !== "\n") i++;
      continue;
    }

    // Identifiers and keywords
    if (isIdentStart(ch)) {
      const startCol = col;
      let word = "";
      while (i < source.length && isIdentPart(source[i]!)) {
        word += source[i];
        i++;
        col++;
      }
      const kind = CS_KEYWORDS.has(word) ? "keyword" : "identifier";
      tokens.push({ kind, value: word, line, col: startCol });
      continue;
    }

    // Numbers
    if (isDigit(ch) || (ch === "." && i + 1 < source.length && isDigit(source[i + 1]!))) {
      const startCol = col;
      let num = "";
      while (i < source.length && (isDigit(source[i]!) || source[i] === "." || source[i] === "_" || /[xXbBoOuUlLfFdDmM]/.test(source[i]!))) {
        num += source[i];
        i++;
        col++;
      }
      tokens.push({ kind: "number", value: num, line, col: startCol });
      continue;
    }

    // Special characters
    const startCol = col;
    switch (ch) {
      case "{": tokens.push({ kind: "lbrace", value: ch, line, col: startCol }); i++; col++; continue;
      case "}": tokens.push({ kind: "rbrace", value: ch, line, col: startCol }); i++; col++; continue;
      case "(": tokens.push({ kind: "lparen", value: ch, line, col: startCol }); i++; col++; continue;
      case ")": tokens.push({ kind: "rparen", value: ch, line, col: startCol }); i++; col++; continue;
      case "[": tokens.push({ kind: "lbracket", value: ch, line, col: startCol }); i++; col++; continue;
      case "]": tokens.push({ kind: "rbracket", value: ch, line, col: startCol }); i++; col++; continue;
      case "<": tokens.push({ kind: "lt", value: ch, line, col: startCol }); i++; col++; continue;
      case ">": tokens.push({ kind: "gt", value: ch, line, col: startCol }); i++; col++; continue;
      case ";": tokens.push({ kind: "semicolon", value: ch, line, col: startCol }); i++; col++; continue;
      case ":": tokens.push({ kind: "colon", value: ch, line, col: startCol }); i++; col++; continue;
      case ",": tokens.push({ kind: "comma", value: ch, line, col: startCol }); i++; col++; continue;
      case ".": tokens.push({ kind: "dot", value: ch, line, col: startCol }); i++; col++; continue;
      case "?": tokens.push({ kind: "question", value: ch, line, col: startCol }); i++; col++; continue;
      case "=":
        if (source[i + 1] === ">") {
          tokens.push({ kind: "arrow", value: "=>", line, col: startCol });
          i += 2; col += 2;
        } else {
          tokens.push({ kind: "equals", value: ch, line, col: startCol });
          i++; col++;
        }
        continue;
    }

    // Skip other operators (+, -, *, /, etc.)
    tokens.push({ kind: "operator", value: ch, line, col: startCol });
    i++;
    col++;
  }

  tokens.push({ kind: "eof", value: "", line, col });
  return tokens;
}

function isIdentStart(ch: string): boolean {
  return (ch >= "a" && ch <= "z") || (ch >= "A" && ch <= "Z") || ch === "_" || ch === "@";
}

function isIdentPart(ch: string): boolean {
  return isIdentStart(ch) || isDigit(ch);
}

function isDigit(ch: string): boolean {
  return ch >= "0" && ch <= "9";
}

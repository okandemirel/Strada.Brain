//! Pattern parser: a port of V8's `RegExpParserImpl` (src/regexp/regexp-parser.cc,
//! V8 13.6 as shipped in Node 24) without the `v` flag. The control flow
//! follows V8 closely so that the same patterns are accepted, the same Annex B
//! fallbacks apply outside Unicode mode and the first error reported is the
//! one V8 reports.
//!
//! The result is an arena of [`Node`]s; flags that modifiers (`(?i:...)`) can
//! change are resolved here, per node.

use super::unicode::{
    DIGIT_RANGES, LINE_TERMINATOR_RANGES, MAX_CP, SPACE_RANGES, WORD_RANGES, close_over_cps,
    is_identifier_part, is_identifier_start, negate_cps, negate_ranges, normalize_cps,
    normalize_ranges, property, widen,
};

/// V8's `RegExpTree::kInfinity`: quantifier bounds saturate here.
pub(super) const INFINITY: u32 = i32::MAX as u32;

/// V8's `RegExpMacroAssembler::kMaxCaptures`.
const MAX_CAPTURES: u32 = 32767;

/// V8's `kEndMarker`.
const END: u32 = 1 << 21;

/// The reasons V8 gives in "Invalid regular expression: /src/flags: reason"
/// that can occur without the `v` flag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ParseError {
    UnterminatedGroup,
    UnmatchedParen,
    EscapeAtEndOfPattern,
    InvalidUnicodeEscape,
    NothingToRepeat,
    RangeOutOfOrder,
    InvalidQuantifier,
    InvalidGroup,
    MultipleFlagDashes,
    RepeatedFlag,
    InvalidFlagGroup,
    TooManyCaptures,
    InvalidCaptureGroupName,
    DuplicateCaptureGroupName,
    InvalidNamedReference,
    InvalidNamedCaptureReference,
    InvalidEscape,
    UnterminatedCharacterClass,
    OutOfOrderCharacterClass,
    InvalidDecimalEscape,
    InvalidPropertyName,
    InvalidClassPropertyName,
    InvalidCharacterClass,
    LoneQuantifierBrackets,
    IncompleteQuantifier,
}

impl ParseError {
    pub(super) fn message(self) -> &'static str {
        match self {
            ParseError::UnterminatedGroup => "Unterminated group",
            ParseError::UnmatchedParen => "Unmatched ')'",
            ParseError::EscapeAtEndOfPattern => "\\ at end of pattern",
            ParseError::InvalidUnicodeEscape => "Invalid Unicode escape",
            ParseError::NothingToRepeat => "Nothing to repeat",
            ParseError::RangeOutOfOrder => "numbers out of order in {} quantifier",
            ParseError::InvalidQuantifier => "Invalid quantifier",
            ParseError::InvalidGroup => "Invalid group",
            ParseError::MultipleFlagDashes => "Multiple dashes in flag group",
            ParseError::RepeatedFlag => "Repeated flag in flag group",
            ParseError::InvalidFlagGroup => "Invalid flag group",
            ParseError::TooManyCaptures => "Too many captures",
            ParseError::InvalidCaptureGroupName => "Invalid capture group name",
            ParseError::DuplicateCaptureGroupName => "Duplicate capture group name",
            ParseError::InvalidNamedReference => "Invalid named reference",
            ParseError::InvalidNamedCaptureReference => "Invalid named capture referenced",
            ParseError::InvalidEscape => "Invalid escape",
            ParseError::UnterminatedCharacterClass => "Unterminated character class",
            ParseError::OutOfOrderCharacterClass => "Range out of order in character class",
            ParseError::InvalidDecimalEscape => "Invalid decimal escape",
            ParseError::InvalidPropertyName => "Invalid property name",
            ParseError::InvalidClassPropertyName => "Invalid property name in character class",
            ParseError::InvalidCharacterClass => "Invalid character class",
            ParseError::LoneQuantifierBrackets => "Lone quantifier brackets",
            ParseError::IncompleteQuantifier => "Incomplete quantifier",
        }
    }
}

/// The flags a group can change with modifiers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) struct ModFlags {
    pub(super) ignore_case: bool,
    pub(super) multiline: bool,
    pub(super) dot_all: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Assertion {
    StartOfInput,
    StartOfLine,
    EndOfInput,
    EndOfLine,
    Boundary,
    NonBoundary,
    /// `\b` with the `u` and `i` flags, where U+017F and U+212A are word
    /// characters too.
    UnicodeBoundary,
    /// `\B` with the `u` and `i` flags.
    UnicodeNonBoundary,
}

pub(super) type NodeId = usize;

#[derive(Clone, Debug)]
pub(super) enum Node {
    Empty,
    /// One code unit.
    Char {
        c: u16,
        icase: bool,
    },
    /// Sorted, merged ranges of code units.
    Class {
        ranges: Vec<(u16, u16)>,
        negated: bool,
        icase: bool,
    },
    /// One code point of sorted, merged ranges (Unicode mode, case folding
    /// and negation already applied): a surrogate pair is one code point, a
    /// surrogate is one only when it is not part of a pair.
    CodePoints {
        ranges: Vec<(u32, u32)>,
    },
    Assert(Assertion),
    Seq(Vec<NodeId>),
    Alt(Vec<NodeId>),
    Capture {
        index: u32,
        body: NodeId,
    },
    Group {
        body: NodeId,
    },
    /// Captures `cap_from + 1 ..= cap_from + cap_count` are inside.
    Look {
        body: NodeId,
        behind: bool,
        negative: bool,
        cap_from: u32,
        cap_count: u32,
    },
    /// A back reference; a named one to duplicate names lists every group
    /// (in the order V8 creates them). The list is empty only while a named
    /// reference waits to be resolved.
    BackRef {
        indices: Vec<u32>,
        icase: bool,
    },
    Quant {
        min: u32,
        max: u32,
        greedy: bool,
        body: NodeId,
    },
}

/// A parsed pattern.
pub(super) struct Ast {
    pub(super) nodes: Vec<Node>,
    /// V8's `min_match()` per node (saturating at [`INFINITY`]).
    pub(super) min_match: Vec<u32>,
    /// Inclusive range of capture indices inside each node (`lo > hi` when none).
    pub(super) caps: Vec<(u32, u32)>,
    pub(super) root: NodeId,
    pub(super) capture_count: u32,
    /// `(name, capture index)` for every named group, sorted by index.
    pub(super) named: Vec<(Vec<u16>, u32)>,
    /// Unicode mode (the `u` flag).
    pub(super) unicode: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GroupType {
    Initial,
    Capture,
    PositiveLookaround,
    NegativeLookaround,
    Grouping,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum InClass {
    Yes,
    No,
}

/// V8's `RegExpBuilder` for one alternative list.
struct Builder {
    flags: ModFlags,
    terms: Vec<NodeId>,
    alternatives: Vec<NodeId>,
    pending_empty: bool,
}

impl Builder {
    fn new(flags: ModFlags) -> Builder {
        Builder {
            flags,
            terms: Vec::new(),
            alternatives: Vec::new(),
            pending_empty: false,
        }
    }
}

/// V8's `RegExpParserState`.
struct State {
    builder: Builder,
    group_type: GroupType,
    behind: bool,
    capture_index: u32,
    capture_name: Option<Vec<u16>>,
    non_participating: (u32, u32),
}

struct Parser<'a> {
    input: &'a [u16],
    current: u32,
    next_pos: usize,
    has_more: bool,
    unicode: bool,
    force_unicode: bool,
    error: Option<ParseError>,
    captures_started: u32,
    capture_count: u32,
    is_scanned_for_captures: bool,
    has_named_captures: bool,
    nodes: Vec<Node>,
    min_match: Vec<u32>,
    max_match: Vec<u32>,
    caps: Vec<(u32, u32)>,
    /// Name -> capture indices, in creation order.
    named_captures: Vec<(Vec<u16>, Vec<u32>)>,
    named_back_references: Vec<(NodeId, Vec<u16>)>,
}

const NO_CAPS: (u32, u32) = (u32::MAX, 0);

fn caps_union(a: (u32, u32), b: (u32, u32)) -> (u32, u32) {
    (a.0.min(b.0), a.1.max(b.1))
}

fn sat_add(a: u32, b: u32) -> u32 {
    a.saturating_add(b).min(INFINITY)
}

fn sat_mul(n: u32, m: u32) -> u32 {
    // V8: if (n > 0 && m > kInfinity / n) kInfinity else n * m
    if n > 0 && m > INFINITY / n {
        INFINITY
    } else {
        n * m
    }
}

const fn ch(c: u8) -> u32 {
    c as u32
}

fn is_decimal_digit(c: u32) -> bool {
    (ch(b'0')..=ch(b'9')).contains(&c)
}

fn hex_value(c: u32) -> Option<u32> {
    match c {
        0x30..=0x39 => Some(c - 0x30),
        0x41..=0x46 => Some(c - 0x41 + 10),
        0x61..=0x66 => Some(c - 0x61 + 10),
        _ => None,
    }
}

fn is_lead(c: u32) -> bool {
    (0xD800..=0xDBFF).contains(&c)
}

fn is_trail(c: u32) -> bool {
    (0xDC00..=0xDFFF).contains(&c)
}

fn combine(lead: u32, trail: u32) -> u32 {
    0x10000 + ((lead - 0xD800) << 10) + (trail - 0xDC00)
}

fn push_code_unit(v: &mut Vec<u16>, c: u32) {
    if c <= 0xFFFF {
        v.push(c as u16);
    } else {
        let c = c - 0x10000;
        v.push((0xD800 + (c >> 10)) as u16);
        v.push((0xDC00 + (c & 0x3FF)) as u16);
    }
}

pub(super) fn parse(input: &[u16], flags: ModFlags, unicode: bool) -> Result<Ast, ParseError> {
    let mut p = Parser {
        input,
        current: END,
        next_pos: 0,
        has_more: true,
        unicode,
        force_unicode: false,
        error: None,
        captures_started: 0,
        capture_count: 0,
        is_scanned_for_captures: false,
        has_named_captures: false,
        nodes: Vec::new(),
        min_match: Vec::new(),
        max_match: Vec::new(),
        caps: Vec::new(),
        named_captures: Vec::new(),
        named_back_references: Vec::new(),
    };
    p.advance();
    let root = p.parse_disjunction(flags);
    if let Some(root) = root {
        p.patch_named_back_references();
        if p.error.is_none() {
            let mut named: Vec<(Vec<u16>, u32)> = Vec::new();
            for (name, indices) in &p.named_captures {
                for &i in indices {
                    named.push((name.clone(), i));
                }
            }
            named.sort_by_key(|&(_, i)| i);
            return Ok(Ast {
                nodes: p.nodes,
                min_match: p.min_match,
                caps: p.caps,
                root,
                capture_count: p.captures_started,
                named,
                unicode,
            });
        }
    }
    Err(p.error.unwrap_or(ParseError::InvalidGroup))
}

impl Parser<'_> {
    // ---- Input handling (V8: Advance, Next, Reset, position, ...) ----

    fn has_next(&self) -> bool {
        self.next_pos < self.input.len()
    }

    fn is_unicode_mode(&self) -> bool {
        self.unicode || self.force_unicode
    }

    /// V8's `ReadNext`: (character, position after it).
    fn read_next(&self) -> (u32, usize) {
        let mut pos = self.next_pos;
        let c0 = u32::from(self.input[pos]);
        let mut result = c0;
        pos += 1;
        if self.is_unicode_mode() && pos < self.input.len() && is_lead(c0) {
            let c1 = u32::from(self.input[pos]);
            if is_trail(c1) {
                result = combine(c0, c1);
                pos += 1;
            }
        }
        (result, pos)
    }

    fn next(&self) -> u32 {
        if self.has_next() {
            self.read_next().0
        } else {
            END
        }
    }

    fn advance(&mut self) {
        if self.has_next() {
            let (c, pos) = self.read_next();
            self.current = c;
            self.next_pos = pos;
        } else {
            self.current = END;
            self.next_pos = self.input.len() + 1;
            self.has_more = false;
        }
    }

    fn advance_by(&mut self, dist: isize) {
        let pos = self.next_pos as isize + dist - 1;
        self.next_pos = if pos < 0 { 0 } else { pos as usize };
        self.advance();
    }

    fn reset(&mut self, pos: usize) {
        self.next_pos = pos;
        self.has_more = pos < self.input.len();
        self.advance();
    }

    fn position(&self) -> usize {
        let rewind = if self.current != END && self.current > 0xFFFF {
            2
        } else {
            1
        };
        self.next_pos.saturating_sub(rewind)
    }

    fn rewind_by_one_codepoint(&mut self) {
        if !self.has_more {
            return;
        }
        let by = if self.current > 0xFFFF { -2 } else { -1 };
        self.advance_by(by);
    }

    fn current(&self) -> u32 {
        self.current
    }

    fn failed(&self) -> bool {
        self.error.is_some()
    }

    fn report_error(&mut self, error: ParseError) {
        if self.error.is_some() {
            return;
        }
        self.error = Some(error);
        self.current = END;
        self.next_pos = self.input.len();
        self.has_more = false;
    }

    // ---- AST construction ----

    fn new_node(&mut self, node: Node) -> NodeId {
        let (min, max, caps) = match &node {
            Node::Empty | Node::Assert(_) => (0, 0, NO_CAPS),
            Node::Char { .. } | Node::Class { .. } => (1, 1, NO_CAPS),
            Node::CodePoints { .. } => (1, 2, NO_CAPS),
            Node::Seq(items) => {
                let mut min = 0;
                let mut max = 0;
                let mut caps = NO_CAPS;
                for &i in items {
                    min = sat_add(min, self.min_match[i]);
                    max = sat_add(max, self.max_match[i]);
                    caps = caps_union(caps, self.caps[i]);
                }
                (min, max, caps)
            }
            Node::Alt(items) => {
                let mut min = INFINITY;
                let mut max = 0;
                let mut caps = NO_CAPS;
                for &i in items {
                    min = min.min(self.min_match[i]);
                    max = max.max(self.max_match[i]);
                    caps = caps_union(caps, self.caps[i]);
                }
                (min, max, caps)
            }
            Node::Capture { index, body } => (
                self.min_match[*body],
                self.max_match[*body],
                caps_union((*index, *index), self.caps[*body]),
            ),
            Node::Group { body } => (
                self.min_match[*body],
                self.max_match[*body],
                self.caps[*body],
            ),
            Node::Look { body, .. } => (0, 0, self.caps[*body]),
            Node::BackRef { .. } => (0, INFINITY, NO_CAPS),
            Node::Quant { min, max, body, .. } => (
                sat_mul(*min, self.min_match[*body]),
                sat_mul(*max, self.max_match[*body]),
                self.caps[*body],
            ),
        };
        self.nodes.push(node);
        self.min_match.push(min);
        self.max_match.push(max);
        self.caps.push(caps);
        self.nodes.len() - 1
    }

    fn add_char(&mut self, b: &mut Builder, c: u32) {
        if self.unicode {
            self.add_code_points(b, vec![(c, c)], false);
            return;
        }
        b.pending_empty = false;
        let icase = b.flags.ignore_case;
        let id = self.new_node(Node::Char { c: c as u16, icase });
        b.terms.push(id);
    }

    /// Adds one code point of `ranges` (Unicode mode): a code unit matcher
    /// when no surrogate and nothing above U+FFFF can match.
    fn add_code_points(&mut self, b: &mut Builder, mut ranges: Vec<(u32, u32)>, negated: bool) {
        b.pending_empty = false;
        normalize_cps(&mut ranges);
        if b.flags.ignore_case {
            ranges = close_over_cps(&ranges);
        }
        if negated {
            ranges = negate_cps(&ranges);
        }
        let units = ranges
            .iter()
            .all(|&(lo, hi)| hi <= 0xFFFF && (hi < 0xD800 || lo > 0xDFFF));
        let node = match ranges.as_slice() {
            &[(lo, hi)] if units && lo == hi => Node::Char {
                c: lo as u16,
                icase: false,
            },
            _ if units => Node::Class {
                ranges: ranges
                    .iter()
                    .map(|&(lo, hi)| (lo as u16, hi as u16))
                    .collect(),
                negated: false,
                icase: false,
            },
            _ => Node::CodePoints { ranges },
        };
        let id = self.new_node(node);
        b.terms.push(id);
    }

    /// The ranges of `\d \D \s \S \w \W` in Unicode mode, where `\w` with
    /// the `i` flag holds every code point that matches a word character.
    fn unicode_class_escape(escape: u32, icase: bool) -> Vec<(u32, u32)> {
        let base = match escape {
            0x64 | 0x44 => widen(DIGIT_RANGES),
            0x73 | 0x53 => widen(SPACE_RANGES),
            _ if icase => close_over_cps(&widen(WORD_RANGES)),
            _ => widen(WORD_RANGES),
        };
        if matches!(escape, 0x44 | 0x53 | 0x57) {
            negate_cps(&base)
        } else {
            base
        }
    }

    fn add_class(&mut self, b: &mut Builder, mut ranges: Vec<(u16, u16)>, negated: bool) {
        b.pending_empty = false;
        normalize_ranges(&mut ranges);
        let icase = b.flags.ignore_case;
        let id = self.new_node(Node::Class {
            ranges,
            negated,
            icase,
        });
        b.terms.push(id);
    }

    fn add_atom(&mut self, b: &mut Builder, id: NodeId) {
        b.pending_empty = false;
        b.terms.push(id);
    }

    fn add_assertion(&mut self, b: &mut Builder, a: Assertion) {
        b.pending_empty = false;
        let id = self.new_node(Node::Assert(a));
        b.terms.push(id);
    }

    fn flush_terms(&mut self, b: &mut Builder) {
        let terms = std::mem::take(&mut b.terms);
        let alt = match terms.len() {
            0 => self.new_node(Node::Empty),
            1 => terms[0],
            _ => self.new_node(Node::Seq(terms)),
        };
        b.alternatives.push(alt);
    }

    fn finish_builder(&mut self, b: &mut Builder) -> NodeId {
        self.flush_terms(b);
        let alts = std::mem::take(&mut b.alternatives);
        match alts.len() {
            0 => self.new_node(Node::Empty),
            1 => alts[0],
            _ => self.new_node(Node::Alt(alts)),
        }
    }

    /// V8's `RegExpBuilder::AddQuantifierToAtom`.
    fn add_quantifier_to_atom(
        &mut self,
        b: &mut Builder,
        min: u32,
        max: u32,
        greedy: bool,
    ) -> bool {
        if b.pending_empty {
            b.pending_empty = false;
            return true;
        }
        let Some(atom) = b.terms.pop() else {
            // Unreachable in V8: a quantifier always follows an atom.
            return false;
        };
        match &self.nodes[atom] {
            Node::Char { .. } | Node::Class { .. } | Node::CodePoints { .. } => {}
            node => {
                if let Node::Look { behind, .. } = node
                    && (*behind || self.unicode)
                {
                    // Lookbehinds are not quantifiable, nor any lookaround in
                    // Unicode mode.
                    return false;
                }
                if self.max_match[atom] == 0 {
                    // Guaranteed to only match an empty string.
                    if min == 0 {
                        return true;
                    }
                    b.terms.push(atom);
                    return true;
                }
            }
        }
        let id = self.new_node(Node::Quant {
            min,
            max,
            greedy,
            body: atom,
        });
        b.terms.push(id);
        true
    }

    // ---- Disjunction ----

    fn is_inside_capture_group(stack: &[State], index: u32) -> bool {
        for s in stack.iter().rev() {
            if s.group_type != GroupType::Capture {
                continue;
            }
            if index == s.capture_index {
                return true;
            }
            if index > s.capture_index {
                return false;
            }
        }
        false
    }

    fn is_inside_named_capture_group(stack: &[State], name: &[u16]) -> bool {
        stack
            .iter()
            .rev()
            .any(|s| s.capture_name.as_deref() == Some(name))
    }

    fn parse_disjunction(&mut self, flags: ModFlags) -> Option<NodeId> {
        let mut stack: Vec<State> = vec![State {
            builder: Builder::new(flags),
            group_type: GroupType::Initial,
            behind: false,
            capture_index: 0,
            capture_name: None,
            non_participating: (0, 0),
        }];
        loop {
            let c = self.current();
            match c {
                END => {
                    if self.failed() {
                        return None;
                    }
                    if stack.len() > 1 {
                        self.report_error(ParseError::UnterminatedGroup);
                        return None;
                    }
                    let mut state = stack.pop()?;
                    return Some(self.finish_builder(&mut state.builder));
                }
                0x29 /* ')' */ => {
                    if stack.len() <= 1 {
                        self.report_error(ParseError::UnmatchedParen);
                        return None;
                    }
                    self.advance();
                    let mut state = stack.pop()?;
                    let body = self.finish_builder(&mut state.builder);
                    let end_capture_index = self.captures_started;
                    let capture_index = state.capture_index;
                    let node = match state.group_type {
                        GroupType::Capture => {
                            // Changed for sb-js: a name repeated inside its own group is V8's
                            // error here, at the inner group's `)`.
                            if let Some(name) = state.capture_name.as_deref()
                                && Self::is_inside_named_capture_group(&stack, name)
                            {
                                self.report_error(ParseError::DuplicateCaptureGroupName);
                                return None;
                            }
                            if state.capture_name.is_some() && !self.create_named_capture_at_index(&state) {
                                return None;
                            }
                            Node::Capture { index: capture_index, body }
                        }
                        GroupType::Grouping => Node::Group { body },
                        GroupType::PositiveLookaround | GroupType::NegativeLookaround => Node::Look {
                            body,
                            behind: state.behind,
                            negative: state.group_type == GroupType::NegativeLookaround,
                            cap_from: capture_index,
                            cap_count: end_capture_index - capture_index,
                        },
                        GroupType::Initial => Node::Empty,
                    };
                    let id = self.new_node(node);
                    let top = stack.last_mut()?;
                    self.add_atom(&mut top.builder, id);
                }
                0x7C /* '|' */ => {
                    self.advance();
                    let captures_started = self.captures_started;
                    let top = stack.last_mut()?;
                    // RegExpParserState::NewAlternative
                    if top.non_participating.1 != 0 {
                        top.non_participating.1 = captures_started;
                    } else {
                        top.non_participating = (top.capture_index, captures_started);
                    }
                    self.flush_terms(&mut top.builder);
                    continue;
                }
                0x2A | 0x2B | 0x3F /* '*' '+' '?' */ => {
                    self.report_error(ParseError::NothingToRepeat);
                    return None;
                }
                0x5E /* '^' */ => {
                    self.advance();
                    let top = stack.last_mut()?;
                    let a = if top.builder.flags.multiline { Assertion::StartOfLine } else { Assertion::StartOfInput };
                    self.add_assertion(&mut top.builder, a);
                    continue;
                }
                0x24 /* '$' */ => {
                    self.advance();
                    let top = stack.last_mut()?;
                    let a = if top.builder.flags.multiline { Assertion::EndOfLine } else { Assertion::EndOfInput };
                    self.add_assertion(&mut top.builder, a);
                    continue;
                }
                0x2E /* '.' */ => {
                    self.advance();
                    let top = stack.last_mut()?;
                    if self.unicode {
                        let ranges = if top.builder.flags.dot_all {
                            vec![(0, MAX_CP)]
                        } else {
                            negate_cps(&widen(LINE_TERMINATOR_RANGES))
                        };
                        self.add_code_points(&mut top.builder, ranges, false);
                    } else {
                        let ranges =
                            if top.builder.flags.dot_all { vec![(0, 0xFFFF)] } else { negate_ranges(LINE_TERMINATOR_RANGES) };
                        self.add_class(&mut top.builder, ranges, false);
                    }
                }
                0x28 /* '(' */ => {
                    let top = stack.last()?;
                    let state = self.parse_open_parenthesis(top)?;
                    stack.push(state);
                    continue;
                }
                0x5B /* '[' */ => {
                    let icase = stack.last()?.builder.flags.ignore_case;
                    let (ranges, negated) = self.parse_character_class(icase)?;
                    let top = stack.last_mut()?;
                    if self.unicode {
                        self.add_code_points(&mut top.builder, ranges, negated);
                    } else {
                        let ranges = ranges.iter().map(|&(lo, hi)| (lo as u16, hi as u16)).collect();
                        self.add_class(&mut top.builder, ranges, negated);
                    }
                }
                0x5C /* '\\' */ => {
                    let next = self.next();
                    match next {
                        END => {
                            self.report_error(ParseError::EscapeAtEndOfPattern);
                            return None;
                        }
                        0x31..=0x39 => {
                            if let Some(index) = self.parse_back_reference_index() {
                                let inside = Self::is_inside_capture_group(&stack, index);
                                if inside {
                                    let top = stack.last_mut()?;
                                    top.builder.pending_empty = true;
                                } else {
                                    let icase = stack.last()?.builder.flags.ignore_case;
                                    let id = self.new_node(Node::BackRef { indices: vec![index], icase });
                                    let top = stack.last_mut()?;
                                    self.add_atom(&mut top.builder, id);
                                }
                            } else if self.unicode {
                                self.report_error(ParseError::InvalidEscape);
                                return None;
                            } else {
                                let first_digit = self.next();
                                let top = stack.last_mut()?;
                                if first_digit == ch(b'8') || first_digit == ch(b'9') {
                                    self.add_char(&mut top.builder, first_digit);
                                    self.advance_by(2);
                                } else {
                                    self.advance();
                                    let octal = self.parse_octal_literal();
                                    self.add_char(&mut top.builder, octal);
                                }
                            }
                        }
                        0x30 /* '0' */ => {
                            self.advance();
                            if self.unicode && is_decimal_digit(self.next()) {
                                self.report_error(ParseError::InvalidDecimalEscape);
                                return None;
                            }
                            let octal = self.parse_octal_literal();
                            let top = stack.last_mut()?;
                            self.add_char(&mut top.builder, octal);
                        }
                        0x62 | 0x42 /* 'b' 'B' */ => {
                            self.advance_by(2);
                            let top = stack.last_mut()?;
                            let a = match (next == 0x62, self.unicode && top.builder.flags.ignore_case) {
                                (true, false) => Assertion::Boundary,
                                (false, false) => Assertion::NonBoundary,
                                (true, true) => Assertion::UnicodeBoundary,
                                (false, true) => Assertion::UnicodeNonBoundary,
                            };
                            self.add_assertion(&mut top.builder, a);
                            continue;
                        }
                        0x64 | 0x44 | 0x73 | 0x53 | 0x77 | 0x57 /* d D s S w W */ => {
                            self.advance_by(2);
                            let top = stack.last_mut()?;
                            if self.unicode {
                                let ranges = Self::unicode_class_escape(next, top.builder.flags.ignore_case);
                                self.add_code_points(&mut top.builder, ranges, false);
                            } else {
                                self.add_class(&mut top.builder, class_escape_ranges(next), false);
                            }
                        }
                        0x70 | 0x50 /* p P */ => {
                            self.advance_by(2);
                            if self.unicode {
                                let Some(ranges) = self.parse_property(next == 0x50) else {
                                    self.report_error(ParseError::InvalidPropertyName);
                                    return None;
                                };
                                let top = stack.last_mut()?;
                                self.add_code_points(&mut top.builder, ranges, false);
                            } else {
                                let top = stack.last_mut()?;
                                self.add_char(&mut top.builder, next);
                            }
                        }
                        _ => {
                            if next == ch(b'k') && (self.unicode || self.has_named_captures(InClass::No)) {
                                self.advance_by(2);
                                if !self.parse_named_back_reference(&mut stack) {
                                    return None;
                                }
                            } else {
                                let c = self.parse_character_escape(InClass::No);
                                if self.failed() {
                                    return None;
                                }
                                let top = stack.last_mut()?;
                                self.add_char(&mut top.builder, c);
                            }
                        }
                    }
                }
                0x7B /* '{' */ => {
                    if self.parse_interval_quantifier().is_some() {
                        self.report_error(ParseError::NothingToRepeat);
                        return None;
                    }
                    if self.unicode {
                        self.report_error(ParseError::LoneQuantifierBrackets);
                        return None;
                    }
                    let top = stack.last_mut()?;
                    self.add_char(&mut top.builder, c);
                    self.advance();
                }
                0x7D | 0x5D /* '}' ']' */ if self.unicode => {
                    self.report_error(ParseError::LoneQuantifierBrackets);
                    return None;
                }
                _ => {
                    // Includes '}' and ']' (Annex B).
                    let top = stack.last_mut()?;
                    self.add_char(&mut top.builder, c);
                    self.advance();
                }
            }

            // Quantifier.
            let (min, max) = match self.current() {
                0x2A => {
                    self.advance();
                    (0, INFINITY)
                }
                0x2B => {
                    self.advance();
                    (1, INFINITY)
                }
                0x3F => {
                    self.advance();
                    (0, 1)
                }
                0x7B => match self.parse_interval_quantifier() {
                    Some((min, max)) => {
                        if max < min {
                            self.report_error(ParseError::RangeOutOfOrder);
                            return None;
                        }
                        (min, max)
                    }
                    None if self.unicode => {
                        self.report_error(ParseError::IncompleteQuantifier);
                        return None;
                    }
                    None => continue,
                },
                _ => continue,
            };
            let greedy = if self.current() == 0x3F {
                self.advance();
                false
            } else {
                true
            };
            let top = stack.last_mut()?;
            let mut builder =
                std::mem::replace(&mut top.builder, Builder::new(ModFlags::default()));
            let ok = self.add_quantifier_to_atom(&mut builder, min, max, greedy);
            stack.last_mut()?.builder = builder;
            if !ok {
                self.report_error(ParseError::InvalidQuantifier);
                return None;
            }
        }
    }

    /// V8's `ParseOpenParenthesis`.
    fn parse_open_parenthesis(&mut self, state: &State) -> Option<State> {
        let mut behind = state.behind;
        let mut is_named_capture = false;
        let mut group_type = GroupType::Capture;
        let mut flags = state.builder.flags;
        let mut parsing_modifiers = false;
        let mut modifiers_polarity = true;
        // Bits: 1 = i, 2 = m, 4 = s.
        let mut modifiers: u8 = 0;
        self.advance();
        if self.current() == ch(b'?') {
            loop {
                let next = self.next();
                match next {
                    0x2D /* '-' */ => {
                        self.advance();
                        parsing_modifiers = true;
                        if !modifiers_polarity {
                            self.report_error(ParseError::MultipleFlagDashes);
                            return None;
                        }
                        modifiers_polarity = false;
                    }
                    0x6D | 0x69 | 0x73 /* m i s */ => {
                        self.advance();
                        parsing_modifiers = true;
                        let bit = match next {
                            0x69 => 1,
                            0x6D => 2,
                            _ => 4,
                        };
                        if modifiers & bit != 0 {
                            self.report_error(ParseError::RepeatedFlag);
                            return None;
                        }
                        modifiers |= bit;
                        match bit {
                            1 => flags.ignore_case = modifiers_polarity,
                            2 => flags.multiline = modifiers_polarity,
                            _ => flags.dot_all = modifiers_polarity,
                        }
                    }
                    0x3A /* ':' */ => {
                        self.advance_by(2);
                        parsing_modifiers = false;
                        group_type = GroupType::Grouping;
                    }
                    0x3D /* '=' */ | 0x21 /* '!' */ => {
                        self.advance_by(2);
                        if parsing_modifiers {
                            self.report_error(ParseError::InvalidGroup);
                            return None;
                        }
                        behind = false;
                        group_type = if next == 0x3D {
                            GroupType::PositiveLookaround
                        } else {
                            GroupType::NegativeLookaround
                        };
                    }
                    0x3C /* '<' */ => {
                        self.advance();
                        if parsing_modifiers {
                            self.report_error(ParseError::InvalidGroup);
                            return None;
                        }
                        let n = self.next();
                        if n == ch(b'=') || n == ch(b'!') {
                            self.advance_by(2);
                            behind = true;
                            group_type = if n == ch(b'=') {
                                GroupType::PositiveLookaround
                            } else {
                                GroupType::NegativeLookaround
                            };
                        } else {
                            is_named_capture = true;
                            self.has_named_captures = true;
                            self.advance();
                        }
                    }
                    _ => {
                        self.report_error(ParseError::InvalidGroup);
                        return None;
                    }
                }
                if !parsing_modifiers {
                    break;
                }
            }
        }
        if !modifiers_polarity && modifiers == 0 {
            self.report_error(ParseError::InvalidFlagGroup);
            return None;
        }
        let mut capture_name = None;
        if group_type == GroupType::Capture {
            if self.captures_started >= MAX_CAPTURES {
                self.report_error(ParseError::TooManyCaptures);
                return None;
            }
            self.captures_started += 1;
            if is_named_capture {
                capture_name = Some(self.parse_capture_group_name()?);
            }
        }
        Some(State {
            builder: Builder::new(flags),
            group_type,
            behind,
            capture_index: self.captures_started,
            capture_name,
            non_participating: state.non_participating,
        })
    }

    /// V8's `ScanForCaptures`.
    fn scan_for_captures(&mut self, in_class: InClass) {
        let saved_position = self.position();
        let mut capture_count = self.captures_started;
        if in_class == InClass::Yes {
            loop {
                let c = self.current();
                if c == END {
                    break;
                }
                self.advance();
                if c == ch(b'\\') {
                    self.advance();
                } else if c == ch(b']') {
                    break;
                }
            }
        }
        loop {
            let n = self.current();
            if n == END {
                break;
            }
            self.advance();
            match n {
                0x5C => self.advance(),
                0x5B => loop {
                    let c = self.current();
                    if c == END {
                        break;
                    }
                    self.advance();
                    if c == ch(b'\\') {
                        self.advance();
                    } else if c == ch(b']') {
                        break;
                    }
                },
                0x28 => {
                    if self.current() == ch(b'?') {
                        self.advance();
                        if self.current() != ch(b'<') {
                            continue;
                        }
                        self.advance();
                        if self.current() == ch(b'=') || self.current() == ch(b'!') {
                            continue;
                        }
                        self.has_named_captures = true;
                    }
                    capture_count += 1;
                }
                _ => {}
            }
        }
        self.capture_count = capture_count;
        self.is_scanned_for_captures = true;
        self.reset(saved_position);
    }

    /// V8's `ParseBackReferenceIndex`.
    fn parse_back_reference_index(&mut self) -> Option<u32> {
        let start = self.position();
        let mut value = self.next() - ch(b'0');
        self.advance_by(2);
        loop {
            let c = self.current();
            if is_decimal_digit(c) {
                value = 10 * value + (c - ch(b'0'));
                if value > MAX_CAPTURES {
                    self.reset(start);
                    return None;
                }
                self.advance();
            } else {
                break;
            }
        }
        if value > self.captures_started {
            if !self.is_scanned_for_captures {
                self.scan_for_captures(InClass::No);
            }
            if value > self.capture_count {
                self.reset(start);
                return None;
            }
        }
        Some(value)
    }

    /// V8's `ParseCaptureGroupName`; the parser is on the first character of
    /// the name.
    fn parse_capture_group_name(&mut self) -> Option<Vec<u16>> {
        self.rewind_by_one_codepoint();
        let mut name = Vec::new();
        self.force_unicode = true;
        let mut at_start = true;
        loop {
            self.advance();
            let mut c = self.current();
            if c == ch(b'\\') && self.next() == ch(b'u') {
                self.advance_by(2);
                match self.parse_unicode_escape() {
                    Some(v) => c = v,
                    None => {
                        self.force_unicode = false;
                        self.report_error(ParseError::InvalidUnicodeEscape);
                        return None;
                    }
                }
                self.rewind_by_one_codepoint();
            }
            if c == ch(b'\\') {
                self.force_unicode = false;
                self.report_error(ParseError::InvalidCaptureGroupName);
                return None;
            }
            if at_start {
                if !is_identifier_start(c) {
                    self.force_unicode = false;
                    self.report_error(ParseError::InvalidCaptureGroupName);
                    return None;
                }
                push_code_unit(&mut name, c);
                at_start = false;
            } else if c == ch(b'>') {
                break;
            } else if is_identifier_part(c) {
                push_code_unit(&mut name, c);
            } else {
                self.force_unicode = false;
                self.report_error(ParseError::InvalidCaptureGroupName);
                return None;
            }
        }
        self.force_unicode = false;
        self.advance();
        Some(name)
    }

    /// V8's `CreateNamedCaptureAtIndex` (with duplicate named groups enabled).
    fn create_named_capture_at_index(&mut self, state: &State) -> bool {
        let Some(name) = state.capture_name.as_ref() else {
            return true;
        };
        let index = state.capture_index;
        let (from, to) = state.non_participating;
        if let Some(entry) = self.named_captures.iter_mut().find(|(n, _)| n == name) {
            for &named_index in &entry.1 {
                if named_index < from || named_index > to {
                    self.report_error(ParseError::DuplicateCaptureGroupName);
                    return false;
                }
            }
            entry.1.push(index);
        } else {
            self.named_captures.push((name.clone(), vec![index]));
        }
        true
    }

    /// V8's `ParseNamedBackReference`; the parser is after `\k`.
    fn parse_named_back_reference(&mut self, stack: &mut [State]) -> bool {
        if self.current() != ch(b'<') {
            self.report_error(ParseError::InvalidNamedReference);
            return false;
        }
        self.advance();
        let Some(name) = self.parse_capture_group_name() else {
            return false;
        };
        if Self::is_inside_named_capture_group(stack, &name) {
            if let Some(top) = stack.last_mut() {
                top.builder.pending_empty = true;
            }
        } else if let Some(top) = stack.last_mut() {
            let icase = top.builder.flags.ignore_case;
            let id = self.new_node(Node::BackRef {
                indices: Vec::new(),
                icase,
            });
            self.add_atom(&mut top.builder, id);
            self.named_back_references.push((id, name));
        }
        true
    }

    /// V8's `PatchNamedBackReferences`.
    fn patch_named_back_references(&mut self) {
        if self.named_back_references.is_empty() {
            return;
        }
        if self.named_captures.is_empty() {
            self.report_error(ParseError::InvalidNamedCaptureReference);
            return;
        }
        let refs = std::mem::take(&mut self.named_back_references);
        for (id, name) in refs {
            let Some((_, indices)) = self.named_captures.iter().find(|(n, _)| *n == name) else {
                self.report_error(ParseError::InvalidNamedCaptureReference);
                return;
            };
            let indices = indices.clone();
            if let Some(Node::BackRef { indices: slot, .. }) = self.nodes.get_mut(id) {
                *slot = indices;
            }
        }
    }

    /// V8's `HasNamedCaptures`.
    fn has_named_captures(&mut self, in_class: InClass) -> bool {
        if self.has_named_captures || self.is_scanned_for_captures {
            return self.has_named_captures;
        }
        self.scan_for_captures(in_class);
        self.has_named_captures
    }

    /// V8's `ParseIntervalQuantifier`; on failure the position is restored.
    fn parse_interval_quantifier(&mut self) -> Option<(u32, u32)> {
        let start = self.position();
        self.advance();
        let mut min: u32 = 0;
        if !is_decimal_digit(self.current()) {
            self.reset(start);
            return None;
        }
        while is_decimal_digit(self.current()) {
            let next = self.current() - ch(b'0');
            if min > (INFINITY - next) / 10 {
                loop {
                    self.advance();
                    if !is_decimal_digit(self.current()) {
                        break;
                    }
                }
                min = INFINITY;
                break;
            }
            min = 10 * min + next;
            self.advance();
        }
        let mut max: u32 = 0;
        if self.current() == ch(b'}') {
            max = min;
            self.advance();
        } else if self.current() == ch(b',') {
            self.advance();
            if self.current() == ch(b'}') {
                max = INFINITY;
                self.advance();
            } else {
                while is_decimal_digit(self.current()) {
                    let next = self.current() - ch(b'0');
                    if max > (INFINITY - next) / 10 {
                        loop {
                            self.advance();
                            if !is_decimal_digit(self.current()) {
                                break;
                            }
                        }
                        max = INFINITY;
                        break;
                    }
                    max = 10 * max + next;
                    self.advance();
                }
                if self.current() != ch(b'}') {
                    self.reset(start);
                    return None;
                }
                self.advance();
            }
        } else {
            self.reset(start);
            return None;
        }
        Some((min, max))
    }

    /// V8's `ParseOctalLiteral`: up to three octal digits below 256.
    fn parse_octal_literal(&mut self) -> u32 {
        let mut value = self.current().wrapping_sub(ch(b'0'));
        self.advance();
        let c = self.current();
        if (ch(b'0')..=ch(b'7')).contains(&c) {
            value = value * 8 + c - ch(b'0');
            self.advance();
            let c = self.current();
            if value < 32 && (ch(b'0')..=ch(b'7')).contains(&c) {
                value = value * 8 + c - ch(b'0');
                self.advance();
            }
        }
        value
    }

    fn parse_hex_escape(&mut self, length: usize) -> Option<u32> {
        let start = self.position();
        let mut val = 0u32;
        for _ in 0..length {
            match hex_value(self.current()) {
                Some(d) => {
                    val = val * 16 + d;
                    self.advance();
                }
                None => {
                    self.reset(start);
                    return None;
                }
            }
        }
        Some(val)
    }

    fn parse_unlimited_length_hex_number(&mut self, max_value: u32) -> Option<u32> {
        let mut x: u32 = 0;
        let mut d = hex_value(self.current())?;
        loop {
            x = x * 16 + d;
            if x > max_value {
                return None;
            }
            self.advance();
            match hex_value(self.current()) {
                Some(v) => d = v,
                None => break,
            }
        }
        Some(x)
    }

    /// V8's `ParseUnicodeEscape`; `\u` has been read.
    fn parse_unicode_escape(&mut self) -> Option<u32> {
        if self.current() == ch(b'{') && self.is_unicode_mode() {
            let start = self.position();
            self.advance();
            if let Some(v) = self.parse_unlimited_length_hex_number(0x10FFFF)
                && self.current() == ch(b'}')
            {
                self.advance();
                return Some(v);
            }
            self.reset(start);
            return None;
        }
        let result = self.parse_hex_escape(4);
        if let Some(value) = result
            && self.is_unicode_mode()
            && is_lead(value)
            && self.current() == ch(b'\\')
        {
            let start = self.position();
            if self.next() == ch(b'u') {
                self.advance_by(2);
                if let Some(trail) = self.parse_hex_escape(4)
                    && is_trail(trail)
                {
                    return Some(combine(value, trail));
                }
            }
            self.reset(start);
        }
        result
    }

    /// V8's `ParseCharacterEscape`; the parser is on the backslash. Returns 0
    /// after reporting an error.
    fn parse_character_escape(&mut self, in_class: InClass) -> u32 {
        self.advance();
        let c = self.current();
        match c {
            0x66 => {
                self.advance();
                return 0x0C;
            }
            0x6E => {
                self.advance();
                return 0x0A;
            }
            0x72 => {
                self.advance();
                return 0x0D;
            }
            0x74 => {
                self.advance();
                return 0x09;
            }
            0x76 => {
                self.advance();
                return 0x0B;
            }
            0x63 /* 'c' */ => {
                let control_letter = self.next();
                let letter = control_letter & !(ch(b'A') ^ ch(b'a'));
                if (ch(b'A')..=ch(b'Z')).contains(&letter) {
                    self.advance_by(2);
                    return control_letter & 0x1F;
                }
                if self.unicode {
                    self.report_error(ParseError::InvalidUnicodeEscape);
                    return 0;
                }
                if in_class == InClass::Yes
                    && (is_decimal_digit(control_letter) || control_letter == ch(b'_'))
                {
                    self.advance_by(2);
                    return control_letter & 0x1F;
                }
                // The backslash is read as a literal character.
                return ch(b'\\');
            }
            0x30 if !is_decimal_digit(self.next()) => {
                self.advance();
                return 0;
            }
            0x30..=0x37 => {
                if self.unicode {
                    self.report_error(ParseError::InvalidDecimalEscape);
                    return 0;
                }
                return self.parse_octal_literal();
            }
            0x78 /* 'x' */ => {
                self.advance();
                if let Some(v) = self.parse_hex_escape(2) {
                    return v;
                }
                if self.unicode {
                    self.report_error(ParseError::InvalidEscape);
                    return 0;
                }
                return ch(b'x');
            }
            0x75 /* 'u' */ => {
                self.advance();
                if let Some(v) = self.parse_unicode_escape() {
                    return v;
                }
                if self.unicode {
                    self.report_error(ParseError::InvalidUnicodeEscape);
                    return 0;
                }
                return ch(b'u');
            }
            _ => {}
        }
        // IdentityEscape.
        if self.unicode {
            let syntax = matches!(
                c,
                0x5E | 0x24
                    | 0x5C
                    | 0x2E
                    | 0x2A
                    | 0x2B
                    | 0x3F
                    | 0x28
                    | 0x29
                    | 0x5B
                    | 0x5D
                    | 0x7B
                    | 0x7D
                    | 0x7C
                    | 0x2F
            );
            if syntax || (in_class == InClass::Yes && c == ch(b'-')) {
                self.advance();
                return c;
            }
            self.report_error(ParseError::InvalidEscape);
            return 0;
        }
        self.advance();
        if c == ch(b'k') && self.has_named_captures(in_class) {
            self.report_error(ParseError::InvalidEscape);
            return 0;
        }
        c
    }

    /// V8's `ParseCharacterClass` (without `/v`); the parser is on `[`.
    /// The ranges are code points in Unicode mode, code units otherwise.
    fn parse_character_class(&mut self, icase: bool) -> Option<(Vec<(u32, u32)>, bool)> {
        self.advance();
        let mut negated = false;
        if self.current() == ch(b'^') {
            negated = true;
            self.advance();
        }
        let mut ranges: Vec<(u32, u32)> = Vec::new();
        if self.current() == ch(b']') {
            self.advance();
            return Some((ranges, negated));
        }
        self.parse_class_ranges(&mut ranges, icase);
        if self.failed() {
            return None;
        }
        if !self.has_more {
            self.report_error(ParseError::UnterminatedCharacterClass);
            return None;
        }
        self.advance();
        Some((ranges, negated))
    }

    /// V8's `ParseClassRanges`.
    fn parse_class_ranges(&mut self, ranges: &mut Vec<(u32, u32)>, icase: bool) {
        while self.has_more && self.current() != ch(b']') {
            let (char_1, is_class_1) = self.parse_class_escape(ranges, icase);
            if self.failed() {
                return;
            }
            if self.current() == ch(b'-') {
                self.advance();
                if !self.has_more {
                    break;
                } else if self.current() == ch(b']') {
                    if !is_class_1 {
                        ranges.push((char_1, char_1));
                    }
                    ranges.push((0x2D, 0x2D));
                    break;
                }
                let (char_2, is_class_2) = self.parse_class_escape(ranges, icase);
                if self.failed() {
                    return;
                }
                if is_class_1 || is_class_2 {
                    if self.unicode {
                        self.report_error(ParseError::InvalidCharacterClass);
                        return;
                    }
                    if !is_class_1 {
                        ranges.push((char_1, char_1));
                    }
                    ranges.push((0x2D, 0x2D));
                    if !is_class_2 {
                        ranges.push((char_2, char_2));
                    }
                    continue;
                }
                if char_1 > char_2 {
                    self.report_error(ParseError::OutOfOrderCharacterClass);
                    return;
                }
                ranges.push((char_1, char_2));
            } else if !is_class_1 {
                ranges.push((char_1, char_1));
            }
        }
    }

    /// V8's `ParseClassEscape`: a class escape is added to `ranges`,
    /// otherwise the character is returned (`(char, false)`).
    fn parse_class_escape(&mut self, ranges: &mut Vec<(u32, u32)>, icase: bool) -> (u32, bool) {
        if self.current() != ch(b'\\') {
            let c = self.current();
            self.advance();
            return (c, false);
        }
        let next = self.next();
        match next {
            0x62 /* 'b' */ => {
                self.advance_by(2);
                return (0x08, false);
            }
            END => {
                self.report_error(ParseError::EscapeAtEndOfPattern);
                return (0, false);
            }
            0x64 | 0x44 | 0x73 | 0x53 | 0x77 | 0x57 => {
                if self.unicode {
                    ranges.extend(Self::unicode_class_escape(next, icase));
                } else {
                    ranges.extend(widen(&class_escape_ranges(next)));
                }
                self.advance_by(2);
                return (0, true);
            }
            0x70 | 0x50 if self.unicode => {
                self.advance_by(2);
                match self.parse_property(next == 0x50) {
                    Some(set) => ranges.extend(set),
                    None => self.report_error(ParseError::InvalidClassPropertyName),
                }
                return (0, true);
            }
            _ => {}
        }
        let c = self.parse_character_escape(InClass::Yes);
        (c, false)
    }

    /// V8's `ParsePropertyClassName` and `AddPropertyClassRange`; the parser
    /// is after `\p` or `\P`. `None` for every error, which V8 reports as an
    /// invalid property name.
    fn parse_property(&mut self, negate: bool) -> Option<Vec<(u32, u32)>> {
        if self.current() != ch(b'{') {
            return None;
        }
        let is_name_char =
            |c: u32| c < 0x80 && (c as u8 == b'_' || (c as u8).is_ascii_alphanumeric());
        let mut name = String::new();
        let mut value: Option<String> = None;
        self.advance();
        while self.current() != ch(b'}') {
            let c = self.current();
            if c == ch(b'=') && value.is_none() {
                value = Some(String::new());
            } else if is_name_char(c) && self.has_next() {
                let part = value.as_mut().unwrap_or(&mut name);
                part.push(char::from(c as u8));
            } else {
                return None;
            }
            self.advance();
        }
        self.advance();
        let set = property(&name, value.as_deref())?;
        Some(if negate {
            negate_cps(set)
        } else {
            set.to_vec()
        })
    }
}

/// The ranges of `\d \D \s \S \w \W` (code units only: without `/u` nothing
/// above U+FFFF can match).
fn class_escape_ranges(escape: u32) -> Vec<(u16, u16)> {
    match escape {
        0x64 => DIGIT_RANGES.to_vec(),
        0x44 => negate_ranges(DIGIT_RANGES),
        0x73 => SPACE_RANGES.to_vec(),
        0x53 => negate_ranges(SPACE_RANGES),
        0x77 => WORD_RANGES.to_vec(),
        _ => negate_ranges(WORD_RANGES),
    }
}

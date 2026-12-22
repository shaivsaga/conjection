//! Backtracking matcher for the regular expression syntax the audit and schema patterns use.
//! `\d`, `\w`, `\s` and `\b` are ASCII, as with Python's `re.A`. Offsets are byte offsets.
//! Matching never recurses on the input and stops after a step budget.

use std::fmt;

/// Flag: ASCII case-insensitive.
pub const IGNORE_CASE: u32 = 1;
/// Flag: `^` and `$` also match at line breaks.
pub const MULTILINE: u32 = 2;

const MAX_NESTING: usize = 32;
const MAX_REPEAT: usize = 1000;
const MAX_PROGRAM: usize = 20_000;
const MAX_STACK: usize = 1 << 22;
const BASE_STEPS: usize = 100_000;
const STEPS_PER_BYTE: usize = 64;

/// The step budget ran out. The text is neither matched nor clean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TooComplex;

impl fmt::Display for TooComplex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("pattern exceeded its step budget")
    }
}

/// Group spans of a match. Group 0 is the whole match.
pub type Groups = Vec<Option<(usize, usize)>>;

#[derive(Debug)]
struct Set {
    ranges: Vec<(u32, u32)>,
    negated: bool,
}

#[derive(Debug)]
enum Node {
    Set(Set),
    Start,
    End,
    Boundary(bool),
    Group(Option<usize>, Box<Node>),
    Look(bool, bool, Box<Node>),
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Repeat(Box<Node>, usize, Option<usize>, bool),
}

#[derive(Clone, Copy, Debug)]
enum Op {
    Set(usize),
    Start,
    End,
    Boundary(bool),
    Save(usize),
    /// Try the first target, keep the second for backtracking.
    Split(usize, usize),
    Jump(usize),
    Look {
        program: usize,
        negated: bool,
        behind: usize,
    },
    Match,
}

/// A compiled pattern.
#[derive(Debug)]
pub struct Regex {
    flags: u32,
    sets: Vec<Set>,
    programs: Vec<Vec<Op>>,
    groups: usize,
    /// ASCII bytes a match can start with; `None` when a match can be empty or unknown.
    first: Option<[bool; 128]>,
}

const DIGIT: &[(u32, u32)] = &[(48, 57)];
const WORD: &[(u32, u32)] = &[(48, 57), (65, 90), (95, 95), (97, 122)];
const SPACE: &[(u32, u32)] = &[(9, 13), (32, 32)];

fn complement(ranges: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut next = 0;
    for &(low, high) in ranges {
        if low > next {
            out.push((next, low - 1));
        }
        next = high + 1;
    }
    out.push((next, 0x10ffff));
    out
}

fn single(n: u32) -> Node {
    Node::Set(Set {
        ranges: vec![(n, n)],
        negated: false,
    })
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    groups: usize,
    depth: usize,
}

enum Escape {
    Char(u32),
    Class(Vec<(u32, u32)>),
}

impl Parser {
    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn next(&mut self) -> Result<char, String> {
        let c = self.peek().ok_or("pattern ends early")?;
        self.pos += 1;
        Ok(c)
    }

    fn eat(&mut self, c: char) -> bool {
        let hit = self.peek() == Some(c);
        if hit {
            self.pos += 1;
        }
        hit
    }

    fn alternation(&mut self) -> Result<Node, String> {
        let mut branches = vec![self.sequence()?];
        while self.eat('|') {
            branches.push(self.sequence()?);
        }
        Ok(if branches.len() == 1 {
            branches.remove(0)
        } else {
            Node::Alt(branches)
        })
    }

    fn sequence(&mut self) -> Result<Node, String> {
        let mut items = Vec::new();
        while !matches!(self.peek(), None | Some('|' | ')')) {
            let atom = self.atom()?;
            items.push(self.repeat(atom)?);
        }
        Ok(Node::Seq(items))
    }

    fn number(&mut self) -> Option<usize> {
        let mut value = None;
        while let Some(d) = self.peek().and_then(|c| c.to_digit(10)) {
            self.pos += 1;
            let total = value.unwrap_or(0usize).saturating_mul(10) + d as usize;
            value = Some(total.min(MAX_REPEAT + 1));
        }
        value
    }

    fn repeat(&mut self, atom: Node) -> Result<Node, String> {
        let (min, max) = match self.peek() {
            Some('*') => (0, None),
            Some('+') => (1, None),
            Some('?') => (0, Some(1)),
            Some('{') => {
                self.pos += 1;
                let min = self.number().ok_or("bad repeat")?;
                let max = if self.eat(',') {
                    self.number()
                } else {
                    Some(min)
                };
                if self.peek() != Some('}') {
                    return Err("bad repeat".into());
                }
                (min, max)
            }
            _ => return Ok(atom),
        };
        self.pos += 1;
        if min > MAX_REPEAT || max.is_some_and(|m| m > MAX_REPEAT || m < min) {
            return Err("repeat out of range".into());
        }
        let lazy = self.eat('?');
        if matches!(self.peek(), Some('*' | '+' | '?' | '{')) {
            return Err("repeat of a repeat".into());
        }
        Ok(Node::Repeat(Box::new(atom), min, max, !lazy))
    }

    fn hex(&mut self, count: usize) -> Result<u32, String> {
        let mut value: u32 = 0;
        for _ in 0..count {
            let digit = self.next()?.to_digit(16).ok_or("bad hex escape")?;
            value = value.saturating_mul(16).saturating_add(digit);
        }
        if value > 0x10ffff {
            return Err("escape out of range".into());
        }
        Ok(value)
    }

    fn escape(&mut self) -> Result<Escape, String> {
        let c = self.next()?;
        Ok(match c {
            'd' => Escape::Class(DIGIT.to_vec()),
            'D' => Escape::Class(complement(DIGIT)),
            'w' => Escape::Class(WORD.to_vec()),
            'W' => Escape::Class(complement(WORD)),
            's' => Escape::Class(SPACE.to_vec()),
            'S' => Escape::Class(complement(SPACE)),
            'n' => Escape::Char(10),
            't' => Escape::Char(9),
            'r' => Escape::Char(13),
            'f' => Escape::Char(12),
            'v' => Escape::Char(11),
            'x' => Escape::Char(self.hex(2)?),
            'u' => Escape::Char(self.hex(4)?),
            'U' => Escape::Char(self.hex(8)?),
            c if c.is_ascii_alphanumeric() => return Err(format!("unsupported escape \\{c}")),
            c => Escape::Char(u32::from(c)),
        })
    }

    fn class(&mut self) -> Result<Set, String> {
        let negated = self.eat('^');
        let mut ranges = Vec::new();
        let mut first = true;
        loop {
            let c = self.next()?;
            if c == ']' && !first {
                return Ok(Set { ranges, negated });
            }
            first = false;
            let low = if c == '\\' {
                match self.escape()? {
                    Escape::Char(n) => n,
                    Escape::Class(more) => {
                        ranges.extend(more);
                        continue;
                    }
                }
            } else {
                u32::from(c)
            };
            let range_follows = self.peek() == Some('-')
                && !matches!(self.chars.get(self.pos + 1), None | Some(']'));
            let high = if range_follows {
                self.pos += 1;
                match self.next()? {
                    '\\' => match self.escape()? {
                        Escape::Char(n) => n,
                        Escape::Class(_) => return Err("class as a range end".into()),
                    },
                    c => u32::from(c),
                }
            } else {
                low
            };
            if high < low {
                return Err("reversed range".into());
            }
            ranges.push((low, high));
        }
    }

    fn atom(&mut self) -> Result<Node, String> {
        Ok(match self.next()? {
            '^' => Node::Start,
            '$' => Node::End,
            '.' => Node::Set(Set {
                ranges: vec![(10, 10)],
                negated: true,
            }),
            '[' => Node::Set(self.class()?),
            '(' => self.group()?,
            '*' | '+' | '?' | '{' => return Err("nothing to repeat".into()),
            '\\' if self.eat('b') => Node::Boundary(true),
            '\\' if self.eat('B') => Node::Boundary(false),
            '\\' => match self.escape()? {
                Escape::Char(n) => single(n),
                Escape::Class(ranges) => Node::Set(Set {
                    ranges,
                    negated: false,
                }),
            },
            c => single(u32::from(c)),
        })
    }

    fn group(&mut self) -> Result<Node, String> {
        self.depth += 1;
        if self.depth > MAX_NESTING {
            return Err("groups nest too deep".into());
        }
        let mut capture = None;
        let mut look = None;
        if self.eat('?') {
            match self.next()? {
                ':' => {}
                '=' => look = Some((false, false)),
                '!' => look = Some((true, false)),
                '<' => match self.next()? {
                    '=' => look = Some((false, true)),
                    '!' => look = Some((true, true)),
                    _ => return Err("unsupported group".into()),
                },
                _ => return Err("unsupported group".into()),
            }
        } else {
            self.groups += 1;
            capture = Some(self.groups);
        }
        let body = Box::new(self.alternation()?);
        if !self.eat(')') {
            return Err("missing )".into());
        }
        self.depth -= 1;
        Ok(match look {
            Some((negated, behind)) => Node::Look(negated, behind, body),
            None => Node::Group(capture, body),
        })
    }
}

/// Characters every match of `node` consumes, if that number is fixed.
fn width(node: &Node) -> Option<usize> {
    match node {
        Node::Set(_) => Some(1),
        Node::Start | Node::End | Node::Boundary(_) | Node::Look(..) => Some(0),
        Node::Group(_, body) => width(body),
        Node::Seq(items) => items
            .iter()
            .try_fold(0usize, |n, i| n.checked_add(width(i)?)),
        Node::Alt(branches) => {
            let mut widths = branches.iter().map(width);
            let first = widths.next()??;
            widths.all(|w| w == Some(first)).then_some(first)
        }
        Node::Repeat(body, min, max, _) => width(body)?
            .checked_mul(*min)
            .filter(|_| Some(*min) == *max),
    }
}

struct Machine<'t> {
    text: &'t str,
    full: bool,
    slots: Vec<usize>,
    stack: Vec<(usize, usize, usize)>,
    steps: usize,
}

impl Regex {
    /// `flags` is a combination of [`IGNORE_CASE`] and [`MULTILINE`], or 0.
    pub fn new(pattern: &str, flags: u32) -> Result<Regex, String> {
        let mut flags = flags;
        let mut pattern = pattern;
        // Leading inline flags, such as (?m) or (?ma).
        if let Some((letters, rest)) = pattern
            .strip_prefix("(?")
            .and_then(|p| p.split_once(')'))
            .filter(|(l, _)| !l.is_empty() && l.chars().all(|c| "ima".contains(c)))
        {
            flags |= if letters.contains('i') {
                IGNORE_CASE
            } else {
                0
            };
            flags |= if letters.contains('m') { MULTILINE } else { 0 };
            pattern = rest;
        }
        let mut parser = Parser {
            chars: pattern.chars().collect(),
            pos: 0,
            groups: 0,
            depth: 0,
        };
        let node = parser.alternation()?;
        if parser.pos != parser.chars.len() {
            return Err("unbalanced )".into());
        }
        let mut regex = Regex {
            flags,
            sets: Vec::new(),
            programs: vec![Vec::new()],
            groups: parser.groups,
            first: None,
        };
        let mut main = vec![Op::Save(0)];
        regex.emit(node, &mut main)?;
        main.push(Op::Save(1));
        main.push(Op::Match);
        regex.programs[0] = main;
        regex.first = regex.first_bytes();
        Ok(regex)
    }

    fn emit(&mut self, node: Node, out: &mut Vec<Op>) -> Result<(), String> {
        if out.len() > MAX_PROGRAM {
            return Err("pattern too large".into());
        }
        match node {
            Node::Set(set) => {
                out.push(Op::Set(self.sets.len()));
                self.sets.push(set);
            }
            Node::Start => out.push(Op::Start),
            Node::End => out.push(Op::End),
            Node::Boundary(wanted) => out.push(Op::Boundary(wanted)),
            Node::Group(None, body) => self.emit(*body, out)?,
            Node::Group(Some(n), body) => {
                out.push(Op::Save(n * 2));
                self.emit(*body, out)?;
                out.push(Op::Save(n * 2 + 1));
            }
            Node::Look(negated, behind, body) => {
                let behind = if behind {
                    width(&body).ok_or("look-behind needs a fixed width")?
                } else {
                    0
                };
                let mut program = Vec::new();
                self.emit(*body, &mut program)?;
                program.push(Op::Match);
                out.push(Op::Look {
                    program: self.programs.len(),
                    negated,
                    behind,
                });
                self.programs.push(program);
            }
            Node::Seq(items) => {
                for item in items {
                    self.emit(item, out)?;
                }
            }
            Node::Alt(branches) => {
                let mut exits = Vec::new();
                let last = branches.len().saturating_sub(1);
                for (i, branch) in branches.into_iter().enumerate() {
                    let split = out.len();
                    if i < last {
                        out.push(Op::Match);
                    }
                    self.emit(branch, out)?;
                    if i < last {
                        exits.push(out.len());
                        out.push(Op::Match);
                        out[split] = Op::Split(split + 1, out.len());
                    }
                }
                let end = out.len();
                for exit in exits {
                    out[exit] = Op::Jump(end);
                }
            }
            Node::Repeat(body, min, max, greedy) => {
                // The copies of a repeated body are relocated from one template.
                let mut template = Vec::new();
                self.emit(*body, &mut template)?;
                let copy = |out: &mut Vec<Op>| -> Result<(), String> {
                    let base = out.len();
                    if base + template.len() > MAX_PROGRAM {
                        return Err("pattern too large".into());
                    }
                    out.extend(template.iter().map(|&op| match op {
                        Op::Split(a, b) => Op::Split(a + base, b + base),
                        Op::Jump(a) => Op::Jump(a + base),
                        other => other,
                    }));
                    Ok(())
                };
                let split = |inside: usize, after: usize| {
                    if greedy {
                        Op::Split(inside, after)
                    } else {
                        Op::Split(after, inside)
                    }
                };
                for _ in 0..min {
                    copy(out)?;
                }
                match max {
                    None => {
                        let top = out.len();
                        out.push(Op::Match);
                        copy(out)?;
                        out.push(Op::Jump(top));
                        out[top] = split(top + 1, out.len());
                    }
                    Some(max) => {
                        let mut skips = Vec::new();
                        for _ in min..max {
                            skips.push(out.len());
                            out.push(Op::Match);
                            copy(out)?;
                        }
                        let end = out.len();
                        for at in skips {
                            out[at] = split(at + 1, end);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    fn in_set(&self, set: &Set, c: char) -> bool {
        let has = |n: u32| set.ranges.iter().any(|&(l, h)| l <= n && n <= h);
        let mut hit = has(u32::from(c));
        if !hit && self.flags & IGNORE_CASE != 0 && c.is_ascii_alphabetic() {
            hit = has(u32::from((c as u8) ^ 32));
        }
        hit != set.negated
    }

    fn first_bytes(&self) -> Option<[bool; 128]> {
        let program = self.programs.first()?;
        let mut first = [false; 128];
        let mut seen = vec![false; program.len()];
        let mut todo = vec![0];
        while let Some(pc) = todo.pop() {
            if std::mem::replace(seen.get_mut(pc)?, true) {
                continue;
            }
            match *program.get(pc)? {
                Op::Set(i) => {
                    let set = self.sets.get(i)?;
                    for b in 0..128u8 {
                        first[usize::from(b)] |= self.in_set(set, char::from(b));
                    }
                }
                Op::Split(a, b) => todo.extend([a, b]),
                Op::Jump(a) => todo.push(a),
                Op::Match => return None,
                // Assertions only narrow, so reading past them keeps a superset.
                _ => todo.push(pc + 1),
            }
        }
        Some(first)
    }

    fn assert_start(&self, text: &str, pos: usize) -> bool {
        pos == 0 || (self.flags & MULTILINE != 0 && text.as_bytes().get(pos - 1) == Some(&b'\n'))
    }

    fn assert_end(&self, text: &str, pos: usize) -> bool {
        let rest = text.as_bytes().get(pos..).unwrap_or_default();
        match rest.first() {
            None => true,
            Some(&b'\n') => rest.len() == 1 || self.flags & MULTILINE != 0,
            Some(_) => false,
        }
    }

    /// Runs one program anchored at `pos`. Recursion only follows the pattern's look-arounds.
    fn run(&self, m: &mut Machine, program: usize, pos: usize) -> Result<bool, TooComplex> {
        const RESTORE: usize = usize::MAX;
        let text = m.text;
        let base = m.stack.len();
        let code = self.programs.get(program).ok_or(TooComplex)?;
        let (mut pc, mut pos) = (0, pos);
        loop {
            m.steps = m.steps.checked_sub(1).ok_or(TooComplex)?;
            if m.stack.len() >= MAX_STACK {
                return Err(TooComplex);
            }
            let ok = match *code.get(pc).ok_or(TooComplex)? {
                Op::Set(i) => {
                    let set = self.sets.get(i).ok_or(TooComplex)?;
                    let c = match text.as_bytes().get(pos) {
                        Some(&b) if b < 128 => Some(char::from(b)),
                        Some(_) => text.get(pos..).and_then(|r| r.chars().next()),
                        None => None,
                    };
                    match c.filter(|&c| self.in_set(set, c)) {
                        Some(c) => {
                            pos += c.len_utf8();
                            true
                        }
                        None => false,
                    }
                }
                Op::Start => self.assert_start(text, pos),
                Op::End => self.assert_end(text, pos),
                Op::Boundary(wanted) => {
                    let word =
                        |b: Option<&u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_');
                    let bytes = text.as_bytes();
                    let before = pos.checked_sub(1).and_then(|p| bytes.get(p));
                    (word(before) != word(bytes.get(pos))) == wanted
                }
                Op::Save(n) => {
                    if let Some(slot) = m.slots.get_mut(n) {
                        m.stack.push((RESTORE, n, *slot));
                        *slot = pos;
                    }
                    true
                }
                Op::Split(a, b) => {
                    m.stack.push((b, pos, 0));
                    pc = a;
                    continue;
                }
                Op::Jump(a) => {
                    pc = a;
                    continue;
                }
                Op::Look {
                    program,
                    negated,
                    behind,
                } => {
                    let mut at = Some(pos);
                    for _ in 0..behind {
                        at = at.and_then(|p| {
                            let c = text.get(..p)?.chars().next_back()?;
                            Some(p - c.len_utf8())
                        });
                    }
                    let found = match at {
                        Some(at) => {
                            let top = m.stack.len();
                            let found = self.run(m, program, at)?;
                            m.stack.truncate(top);
                            found
                        }
                        None => false,
                    };
                    found != negated
                }
                Op::Match => {
                    if program != 0 || !m.full || pos == text.len() {
                        return Ok(true);
                    }
                    false
                }
            };
            if ok {
                pc += 1;
                continue;
            }
            loop {
                if m.stack.len() <= base {
                    return Ok(false);
                }
                match m.stack.pop() {
                    Some((RESTORE, n, old)) => {
                        if let Some(slot) = m.slots.get_mut(n) {
                            *slot = old;
                        }
                    }
                    Some((target, at, _)) => {
                        pc = target;
                        pos = at;
                        break;
                    }
                    None => return Ok(false),
                }
            }
        }
    }

    fn search(&self, text: &str, from: usize, full: bool) -> Result<Option<Groups>, TooComplex> {
        let mut m = Machine {
            text,
            full,
            slots: vec![usize::MAX; (self.groups + 1) * 2],
            stack: Vec::new(),
            steps: BASE_STEPS.saturating_add(text.len().saturating_mul(STEPS_PER_BYTE)),
        };
        let bytes = text.as_bytes();
        let mut pos = from;
        while pos <= text.len() {
            let skip = !full
                && self.first.is_some_and(|first| match bytes.get(pos) {
                    Some(&b) if b < 128 => !first[usize::from(b)],
                    Some(_) => false,
                    None => true,
                });
            if !skip && text.is_char_boundary(pos) {
                m.stack.clear();
                if self.run(&mut m, 0, pos)? {
                    let groups = m
                        .slots
                        .chunks_exact(2)
                        .map(|s| (s[0] != usize::MAX && s[1] != usize::MAX).then(|| (s[0], s[1])))
                        .collect();
                    return Ok(Some(groups));
                }
                m.slots.fill(usize::MAX);
            }
            if full {
                break;
            }
            pos += 1;
        }
        Ok(None)
    }

    /// Leftmost match starting at or after `from`, with its groups.
    pub fn captures_at(&self, text: &str, from: usize) -> Result<Option<Groups>, TooComplex> {
        self.search(text, from, false)
    }

    /// Span of the leftmost match, like Python's `search`.
    pub fn find(&self, text: &str) -> Result<Option<(usize, usize)>, TooComplex> {
        Ok(self
            .search(text, 0, false)?
            .and_then(|g| g.first().copied().flatten()))
    }

    pub fn is_match(&self, text: &str) -> Result<bool, TooComplex> {
        Ok(self.search(text, 0, false)?.is_some())
    }

    /// Like Python's `fullmatch`: the groups, if the whole text matches.
    pub fn full_captures(&self, text: &str) -> Result<Option<Groups>, TooComplex> {
        self.search(text, 0, true)
    }

    /// Like Python's `findall`: group 1 of each match, or the match when there are no groups.
    pub fn find_all<'t>(&self, text: &'t str) -> Result<Vec<&'t str>, TooComplex> {
        let wanted = usize::from(self.groups > 0);
        let mut found = Vec::new();
        let mut from = 0;
        while let Some(groups) = self.search(text, from, false)? {
            let Some((start, end)) = groups.first().copied().flatten() else {
                break;
            };
            let span = groups.get(wanted).copied().flatten();
            found.push(span.and_then(|(s, e)| text.get(s..e)).unwrap_or_default());
            from = if end > start { end } else { end + 1 };
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn re(pattern: &str) -> Regex {
        Regex::new(pattern, 0).unwrap()
    }

    #[test]
    fn syntax_the_patterns_use() {
        assert_eq!(re(r"a{2,3}").find("xaaaa"), Ok(Some((1, 4))));
        assert_eq!(re(r"a{2,3}?").find("xaaaa"), Ok(Some((1, 3))));
        assert_eq!(
            re(r"(?<![\w-])--[a-z]+").find_all("a--no --yes"),
            Ok(vec!["--yes"])
        );
        assert_eq!(
            re(r"(?m)^k (\w+)").find_all("k a\n k b\nk c"),
            Ok(vec!["a", "c"])
        );
        assert_eq!(re(r"\bab\b").find("cab ab"), Ok(Some((4, 6))));
        assert_eq!(re(r"[\x80-\U0010ffff]+").find("aé😀b"), Ok(Some((1, 7))));
        assert_eq!(re(r"x(?!yz)").find("xyz xy"), Ok(Some((4, 5))));
        assert_eq!(re("a$").is_match("a\n"), Ok(true));
        assert_eq!(re("a$").full_captures("a\n"), Ok(None));
        let folded = Regex::new("ab[^c]", IGNORE_CASE).unwrap();
        assert_eq!(folded.is_match("ABC"), Ok(false));
        assert_eq!(folded.is_match("ABD"), Ok(true));
    }

    #[test]
    fn bad_patterns_are_errors() {
        for bad in [
            "(", ")", "[a", "a{2,1}", "a{9999}", "*a", "a**", r"\q", "(?<=a+)", "a\\",
        ] {
            assert!(Regex::new(bad, 0).is_err(), "{bad}");
        }
        assert!(Regex::new(&("(".repeat(10_000) + &")".repeat(10_000)), 0).is_err());
    }

    #[test]
    fn runaway_matching_is_reported() {
        let text = "a".repeat(64) + "b";
        assert_eq!(re("(a|a)*c").is_match(&text), Err(TooComplex));
        assert_eq!(re("(a*)*c").is_match(&text), Err(TooComplex));
        // A long line that simply fails is not runaway.
        let line = "a.".repeat(100_000);
        assert_eq!(re(r"[\w.]@[a-z]+\.[a-z]{2,}").is_match(&line), Ok(false));
    }
}

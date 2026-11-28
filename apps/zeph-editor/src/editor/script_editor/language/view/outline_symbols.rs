use super::{Token, TokenKind, lexical, property_declarations, rust_lexical};

pub(super) const RETURNED_FUNCTION: &str = "Returned function";

pub(super) struct Symbol {
    pub(super) name: String,
    pub(super) byte: usize,
    pub(super) line: usize,
}

pub(super) fn symbols(source: &str, luau: bool) -> Vec<Symbol> {
    let header = if luau {
        0
    } else {
        property_declarations::rust_header_start(source)
    };
    let tokens = if luau {
        lexical::tokens(source).collect()
    } else {
        rust_lexical::tokens(&source[header..])
            .map(|mut token| {
                token.bytes.start += header;
                token.bytes.end += header;
                token
            })
            .collect()
    };
    let code = Code { source, tokens };
    let mut names = Vec::new();
    for token in &code.tokens {
        if token.kind != TokenKind::Keyword {
            continue;
        }
        let name = match (luau, &source[token.bytes.clone()]) {
            (true, "function") => code.luau_function(token),
            (false, "fn") => code.rust_function(token),
            _ => None,
        };
        names.extend(name);
    }
    names.sort_by_key(|(byte, _)| *byte);
    let mut line = 1;
    let mut previous = 0;
    names
        .into_iter()
        .map(|(byte, name)| {
            line += source.as_bytes()[previous..byte]
                .iter()
                .filter(|&&byte| byte == b'\n')
                .count();
            previous = byte;
            Symbol { name, byte, line }
        })
        .collect()
}

struct Code<'a> {
    source: &'a str,
    tokens: Vec<Token>,
}

impl<'a> Code<'a> {
    fn rust_function(&self, token: &Token) -> Option<(usize, String)> {
        let before = &self.source[..token.bytes.start];
        if before.ends_with(rust_word) || before.ends_with(['\'', '$']) || before.ends_with("r#") {
            return None;
        }
        let start = self.after(token.bytes.end);
        let identifier = start + 2 * usize::from(self.source[start..].starts_with("r#"));
        let (end, _) = self.word(identifier, rust_word, |ch| ch == '_' || ch.is_alphabetic())?;
        let tail = &self.source[self.after(end)..];
        (tail.is_empty() || tail.starts_with(['(', '<']))
            .then(|| (start, self.source[start..end].to_owned()))
    }

    fn luau_function(&self, token: &Token) -> Option<(usize, String)> {
        let start = self.after(token.bytes.end);
        if self.source[start..].starts_with(['(', '<']) {
            let before = self.before(token.bytes.start);
            if self
                .token_before(before)
                .is_some_and(|token| token.kind == TokenKind::Literal && token.bytes.end >= before)
            {
                return None;
            }
            if self.word_before(before) == Some("return") {
                return Some((token.bytes.start, RETURNED_FUNCTION.into()));
            }
            return self.luau_assignment(before);
        }

        let (mut end, word) = self.luau_word(start)?;
        let mut name = word.to_owned();
        loop {
            let at = self.after(end);
            let tail = &self.source[at..];
            let Some(separator @ ('.' | ':')) = tail.chars().next() else {
                return (tail.is_empty() || tail.starts_with(['(', '<'])).then_some((start, name));
            };
            let (next, member) = self.luau_word(self.after(at + 1))?;
            name.push(separator);
            name.push_str(member);
            end = next;
            if separator == ':' {
                let tail = &self.source[self.after(end)..];
                return (tail.is_empty() || tail.starts_with(['(', '<'])).then_some((start, name));
            }
        }
    }

    fn luau_assignment(&self, before: usize) -> Option<(usize, String)> {
        let left = self.source[..before].strip_suffix('=')?;
        if left.ends_with(['=', '~', '>', '<']) {
            return None;
        }
        let end = self.before(left.len());
        if let Some((start, words)) = self.luau_path_before(end)
            && !self.source[..self.before(start)].ends_with(':')
        {
            return Some((start, words.join(".")));
        }
        let (start, name) = self.typed_local(end)?;
        Some((start, name.to_owned()))
    }

    fn typed_local(&self, mut end: usize) -> Option<(usize, &'a str)> {
        if self.source[..end].ends_with('>') {
            end = self.before(self.generic_start(end)?);
        }
        let (start, _) = self.luau_path_before(end)?;
        let left = self.source[..self.before(start)].strip_suffix(':')?;
        let end = self.before(left.len());
        let name = self.word_before(end)?;
        let start = end - name.len();
        (self.word_before(self.before(start)) == Some("local")).then_some((start, name))
    }

    fn generic_start(&self, mut end: usize) -> Option<usize> {
        let mut depth = 0;
        let index = self.tokens.partition_point(|token| token.bytes.end <= end);
        let mut hidden = self.tokens[..index]
            .iter()
            .rev()
            .filter(|token| matches!(token.kind, TokenKind::Comment | TokenKind::Literal))
            .peekable();
        while let Some((at, ch)) = self.source[..end].char_indices().next_back() {
            if hidden.peek().is_some_and(|token| token.bytes.end == end) {
                end = hidden.next()?.bytes.start;
                continue;
            }
            match ch {
                '>' if !self.source[..at].ends_with('-') => depth += 1,
                '<' if depth == 1 => return Some(at),
                '<' => depth -= 1,
                '=' | ';' => return None,
                _ => {}
            }
            end = at;
        }
        None
    }

    fn luau_path_before(&self, end: usize) -> Option<(usize, Vec<&'a str>)> {
        let word = self.word_before(end)?;
        let mut start = end - word.len();
        let mut words = vec![word];
        while let Some(left) = self.source[..self.before(start)].strip_suffix('.') {
            let end = self.before(left.len());
            let word = self.word_before(end)?;
            start = end - word.len();
            words.push(word);
        }
        words.reverse();
        Some((start, words))
    }

    fn luau_word(&self, at: usize) -> Option<(usize, &'a str)> {
        self.word(at, luau_word, |ch| ch == '_' || ch.is_ascii_alphabetic())
    }

    fn word(
        &self,
        at: usize,
        continuation: impl Fn(char) -> bool,
        start: impl FnOnce(char) -> bool,
    ) -> Option<(usize, &'a str)> {
        let text = &self.source[at..];
        let word = text
            .split_once(|ch| !continuation(ch))
            .map_or(text, |(word, _)| word);
        start(word.chars().next()?).then_some((at + word.len(), word))
    }

    fn word_before(&self, end: usize) -> Option<&'a str> {
        let text = &self.source[..end];
        let start = text.trim_end_matches(luau_word).len();
        let word = &text[start..];
        word.starts_with(|ch: char| ch == '_' || ch.is_ascii_alphabetic())
            .then_some(word)
    }

    fn after(&self, mut at: usize) -> usize {
        loop {
            at = self.source.len() - self.source[at..].trim_start().len();
            let index = self.tokens.partition_point(|token| token.bytes.start < at);
            match self.tokens.get(index) {
                Some(token) if token.bytes.start == at && token.kind == TokenKind::Comment => {
                    at = token.bytes.end;
                }
                _ => return at,
            }
        }
    }

    fn before(&self, mut at: usize) -> usize {
        loop {
            at = self.source[..at].trim_end().len();
            let Some(token) = self.token_before(at) else {
                return at;
            };
            if token.bytes.end < at || token.kind != TokenKind::Comment {
                return at;
            }
            at = token.bytes.start;
        }
    }

    fn token_before(&self, at: usize) -> Option<&Token> {
        let index = self.tokens.partition_point(|token| token.bytes.start < at);
        self.tokens.get(index.checked_sub(1)?)
    }
}

fn luau_word(ch: char) -> bool {
    ch == '_' || ch.is_ascii_alphanumeric()
}

fn rust_word(ch: char) -> bool {
    ch == '_' || ch.is_alphanumeric()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outline(source: &str, luau: bool) -> Vec<(String, usize, usize)> {
        symbols(source, luau)
            .into_iter()
            .map(|symbol| (symbol.name, symbol.line, symbol.byte))
            .collect()
    }

    #[test]
    fn luau_outline_finds_declarations_assignments_and_the_returned_callback() {
        let source = concat!(
            "-- café\r\n",
            "local function helper(\r\n",
            "function Actor --[[comment]] .motion:step<T>(\r\n",
            "Actor.update = -- trivia with trailing spaces  \r\nfunction(\r\n",
            "local update: Zeph.ConfiguredUpdate<Settings --[[ < ]]> = function(\r\n",
            "return --[[note]] function(\r\n",
        );
        let expected = [
            ("helper", 2, "helper"),
            ("Actor.motion:step", 3, "Actor --"),
            ("Actor.update", 4, "Actor.update"),
            ("update", 6, "update:"),
            ("Returned function", 7, "function(\r\n"),
        ];
        let expected: Vec<_> = expected
            .into_iter()
            .map(|(name, line, target)| (name.to_owned(), line, source.rfind(target).unwrap()))
            .collect();
        assert_eq!(outline(source, true), expected);
    }

    #[test]
    fn luau_outline_ignores_literals_comments_and_incidental_callbacks() {
        let source = concat!(
            "--[[ function ignored() end ]]\n",
            "local display = [=[ return function() end ]=]\n",
            "local display2 = 'function also_ignored()'\n",
            "local display3 = `function still_ignored()`\n",
            "items:map(function(x) return x end)\n",
            "if value == function() end then end\n",
            "local broken = 'unfinished return\n",
            "function() end\n",
            "function visible("
        );
        assert_eq!(
            outline(source, true),
            vec![("visible".into(), 9, source.find("visible").unwrap())]
        );
    }

    #[test]
    fn rust_outline_finds_named_items_and_skips_function_pointer_types() {
        let source = concat!(
            "#!/usr/bin/env rust-script fn shebang()\n",
            "/* café: /* fn nested() {} */ fn ignored() {} */\n",
            "const TEXT: &str = r#\"fn also_ignored() {}\"#;\n",
            "type Callback = unsafe extern \"C\" fn(actor: u32);\n",
            "impl Actor { pub async fn run<T>(&self) {} }\n",
            "fn /* signature */ r#type() {\n",
            "fn régler("
        );
        assert_eq!(
            outline(source, false),
            vec![
                ("run".into(), 5, source.find("run<T>").unwrap()),
                ("r#type".into(), 6, source.find("r#type").unwrap()),
                ("régler".into(), 7, source.find("régler").unwrap()),
            ]
        );
    }
}

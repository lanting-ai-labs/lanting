//! Parser and evaluator for trusted `.codex/rules/*.rules` command policies.

use std::collections::HashMap;

/// Policy decision produced by a command rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum CommandRuleDecision {
    /// Execute without prompting.
    Allow,
    /// Ask the user before execution.
    Prompt,
    /// Refuse execution.
    Forbidden,
}

impl CommandRuleDecision {
    fn parse(value: &str) -> Option<Self> {
        match value {
            "allow" => Some(Self::Allow),
            "prompt" => Some(Self::Prompt),
            "forbidden" => Some(Self::Forbidden),
            _ => None,
        }
    }
}

/// One argument position in a command prefix.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandPatternElement {
    /// Exact argument.
    Literal(String),
    /// Any one of the listed arguments.
    AnyOf(Vec<String>),
}

impl CommandPatternElement {
    fn matches(&self, value: &str) -> bool {
        match self {
            Self::Literal(expected) => expected == value,
            Self::AnyOf(values) => values.iter().any(|candidate| candidate == value),
        }
    }
}

/// One validated `prefix_rule(...)` declaration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandPrefixRule {
    /// Source file name used in diagnostics.
    pub source: String,
    /// Required command prefix.
    pub pattern: Vec<CommandPatternElement>,
    /// Rule decision.
    pub decision: CommandRuleDecision,
    /// Optional human-readable rationale.
    pub justification: Option<String>,
}

/// Result of evaluating one shell command against a rule set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandRuleEvaluation {
    /// Strictest decision across all parsed command segments.
    pub decision: CommandRuleDecision,
    /// Why a forbidden command was blocked.
    pub reason: Option<String>,
    /// Rule source that produced the winning decision.
    pub source: Option<String>,
}

/// A collection of command prefix rules.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CommandRuleSet {
    rules: Vec<CommandPrefixRule>,
}

impl CommandRuleSet {
    /// Parses a Starlark subset containing only `prefix_rule(...)` calls.
    pub fn parse(source: &str, text: &str) -> Result<Self, String> {
        let tokens = lex(text)?;
        let mut parser = Parser::new(tokens);
        let mut rules = Vec::new();
        while !parser.eof() {
            let rule = parser.parse_rule(source)?;
            rules.push(rule);
        }
        Ok(Self { rules })
    }

    /// Appends rules from another validated file.
    pub fn extend(&mut self, other: Self) {
        self.rules.extend(other.rules);
    }

    /// Returns the number of loaded rules.
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    /// Returns whether no rules were loaded.
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// Evaluates one shell command.
    pub fn evaluate(&self, command: &str, baseline: CommandRuleDecision) -> CommandRuleEvaluation {
        let candidates = command_argument_lists(command);
        let mut overall: Option<CommandRuleDecision> = None;
        let mut reason = None;
        let mut source = None;
        for arguments in candidates {
            let mut matched: Option<(&CommandPrefixRule, CommandRuleDecision)> = None;
            for rule in &self.rules {
                if !rule.matches(&arguments) {
                    continue;
                }
                if matched.is_none_or(|(_, decision)| rule.decision > decision) {
                    matched = Some((rule, rule.decision));
                }
            }
            let (decision, matched_rule) = match matched {
                Some((rule, decision)) => (decision, Some(rule)),
                None => (baseline, None),
            };
            if overall.is_none_or(|current| decision > current)
                || (reason.is_none() && decision == CommandRuleDecision::Forbidden)
            {
                overall = Some(decision);
                reason = matched_rule.and_then(rule_reason);
                source = matched_rule.map(|rule| rule.source.clone());
            }
        }
        CommandRuleEvaluation {
            decision: overall.unwrap_or(baseline),
            reason,
            source,
        }
    }
}

fn rule_reason(rule: &CommandPrefixRule) -> Option<String> {
    rule.justification
        .clone()
        .or_else(|| Some(format!("command is forbidden by {}", rule.source)))
}

impl CommandPrefixRule {
    fn matches(&self, arguments: &[String]) -> bool {
        arguments.len() >= self.pattern.len()
            && self
                .pattern
                .iter()
                .zip(arguments)
                .all(|(element, value)| element.matches(value))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Ident(String),
    String(String),
    List(Vec<Token>),
    LParen,
    RParen,
    LBracket,
    RBracket,
    Comma,
    Equals,
}

struct Parser {
    tokens: Vec<Token>,
    position: usize,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            position: 0,
        }
    }

    fn eof(&self) -> bool {
        self.position >= self.tokens.len()
    }

    fn next(&mut self) -> Option<Token> {
        let token = self.tokens.get(self.position).cloned();
        self.position += usize::from(token.is_some());
        token
    }

    fn expect(&mut self, expected: Token) -> Result<(), String> {
        match self.next() {
            Some(token) if token == expected => Ok(()),
            Some(token) => Err(format!("expected {expected:?}, got {token:?}")),
            None => Err(format!("expected {expected:?}, reached end of file")),
        }
    }

    fn parse_rule(&mut self, source: &str) -> Result<CommandPrefixRule, String> {
        match self.next() {
            Some(Token::Ident(name)) if name == "prefix_rule" => {}
            Some(token) => return Err(format!("expected prefix_rule, got {token:?}")),
            None => return Err("expected prefix_rule".to_owned()),
        }
        self.expect(Token::LParen)?;
        let mut fields = HashMap::new();
        while !matches!(self.tokens.get(self.position), Some(Token::RParen)) {
            let key = match self.next() {
                Some(Token::Ident(key)) => key,
                Some(token) => return Err(format!("expected field name, got {token:?}")),
                None => return Err("unterminated prefix_rule".to_owned()),
            };
            self.expect(Token::Equals)?;
            let value = self.parse_value()?;
            if fields.insert(key.clone(), value).is_some() {
                return Err(format!("duplicate prefix_rule field {key}"));
            }
            if matches!(self.tokens.get(self.position), Some(Token::Comma)) {
                self.position += 1;
            } else if !matches!(self.tokens.get(self.position), Some(Token::RParen)) {
                return Err("expected comma or closing parenthesis".to_owned());
            }
        }
        self.expect(Token::RParen)?;
        for key in fields.keys() {
            if !matches!(
                key.as_str(),
                "pattern" | "decision" | "justification" | "match" | "not_match"
            ) {
                return Err(format!("unsupported prefix_rule field {key}"));
            }
        }
        let pattern = parse_pattern(
            fields
                .remove("pattern")
                .ok_or_else(|| "prefix_rule requires pattern".to_owned())?,
        )?;
        let decision = match fields.remove("decision") {
            None => CommandRuleDecision::Allow,
            Some(Token::String(value)) => CommandRuleDecision::parse(&value)
                .ok_or_else(|| format!("unsupported rule decision {value:?}"))?,
            Some(token) => return Err(format!("decision must be a string, got {token:?}")),
        };
        let justification = match fields.remove("justification") {
            None => None,
            Some(Token::String(value))
                if !value.trim().is_empty() && value.chars().count() <= 500 =>
            {
                Some(value.trim().to_owned())
            }
            Some(Token::String(_)) => {
                return Err("justification must be between 1 and 500 characters".to_owned());
            }
            Some(token) => return Err(format!("justification must be a string, got {token:?}")),
        };
        let match_examples = parse_string_list(fields.remove("match"), "match")?;
        let not_match_examples = parse_string_list(fields.remove("not_match"), "not_match")?;
        let rule = CommandPrefixRule {
            source: source.to_owned(),
            pattern,
            decision,
            justification,
        };
        validate_rule_examples(&rule, &match_examples, &not_match_examples)?;
        Ok(rule)
    }

    fn parse_value(&mut self) -> Result<Token, String> {
        match self.next() {
            Some(Token::String(value)) => Ok(Token::String(value)),
            Some(Token::LBracket) => {
                let mut values = Vec::new();
                while !matches!(self.tokens.get(self.position), Some(Token::RBracket)) {
                    values.push(self.parse_value()?);
                    if matches!(self.tokens.get(self.position), Some(Token::Comma)) {
                        self.position += 1;
                    } else if !matches!(self.tokens.get(self.position), Some(Token::RBracket)) {
                        return Err("expected comma or closing bracket".to_owned());
                    }
                }
                self.expect(Token::RBracket)?;
                Ok(Token::List(values))
            }
            Some(token) => Err(format!("expected string or list, got {token:?}")),
            None => Err("expected value, reached end of file".to_owned()),
        }
    }
}

fn parse_pattern(value: Token) -> Result<Vec<CommandPatternElement>, String> {
    let Token::List(values) = value else {
        return Err("pattern must be a non-empty list".to_owned());
    };
    if values.is_empty() {
        return Err("pattern must be a non-empty list".to_owned());
    }
    values
        .into_iter()
        .map(|value| match value {
            Token::String(text) if !text.is_empty() => Ok(CommandPatternElement::Literal(text)),
            Token::String(_) => Err("pattern entries must not be empty".to_owned()),
            Token::List(values) if !values.is_empty() => {
                let mut alternatives = Vec::new();
                for value in values {
                    let Token::String(text) = value else {
                        return Err("pattern unions must contain only strings".to_owned());
                    };
                    if text.is_empty() {
                        return Err("pattern alternatives must not be empty".to_owned());
                    }
                    alternatives.push(text);
                }
                Ok(CommandPatternElement::AnyOf(alternatives))
            }
            Token::List(_) => Err("pattern unions must not be empty".to_owned()),
            _ => Err("pattern entries must be strings or string lists".to_owned()),
        })
        .collect()
}

fn parse_string_list(value: Option<Token>, field: &str) -> Result<Vec<String>, String> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let Token::List(values) = value else {
        return Err(format!("{field} must be a list of strings"));
    };
    values
        .into_iter()
        .map(|value| match value {
            Token::String(text) if !text.trim().is_empty() && text.chars().count() <= 2_000 => {
                Ok(text)
            }
            Token::String(_) => Err(format!(
                "{field} entries must be between 1 and 2000 characters"
            )),
            _ => Err(format!("{field} must contain only strings")),
        })
        .collect()
}

fn validate_rule_examples(
    rule: &CommandPrefixRule,
    matches: &[String],
    not_matches: &[String],
) -> Result<(), String> {
    for example in matches {
        if !command_argument_lists(example)
            .iter()
            .any(|arguments| rule.matches(arguments))
        {
            return Err(format!(
                "{}: match example does not match pattern: {example}",
                rule.source
            ));
        }
    }
    for example in not_matches {
        if command_argument_lists(example)
            .iter()
            .any(|arguments| rule.matches(arguments))
        {
            return Err(format!(
                "{}: not_match example unexpectedly matches: {example}",
                rule.source
            ));
        }
    }
    Ok(())
}

fn lex(text: &str) -> Result<Vec<Token>, String> {
    let mut chars = text.chars().peekable();
    let mut tokens = Vec::new();
    while let Some(&ch) = chars.peek() {
        match ch {
            ' ' | '\t' | '\r' | '\n' => {
                chars.next();
            }
            '#' => {
                chars.next();
                for next in chars.by_ref() {
                    if next == '\n' {
                        break;
                    }
                }
            }
            '(' => {
                chars.next();
                tokens.push(Token::LParen);
            }
            ')' => {
                chars.next();
                tokens.push(Token::RParen);
            }
            '[' => {
                chars.next();
                tokens.push(Token::LBracket);
            }
            ']' => {
                chars.next();
                tokens.push(Token::RBracket);
            }
            ',' => {
                chars.next();
                tokens.push(Token::Comma);
            }
            '=' => {
                chars.next();
                tokens.push(Token::Equals);
            }
            '"' | '\'' => {
                let quote = chars.next().unwrap_or_default();
                let mut value = String::new();
                let mut closed = false;
                while let Some(next) = chars.next() {
                    if next == quote {
                        closed = true;
                        break;
                    }
                    if next == '\\' {
                        let escaped = chars
                            .next()
                            .ok_or_else(|| "unterminated escape in string".to_owned())?;
                        value.push(match escaped {
                            'n' => '\n',
                            'r' => '\r',
                            't' => '\t',
                            '\\' => '\\',
                            '"' => '"',
                            '\'' => '\'',
                            other => other,
                        });
                    } else {
                        value.push(next);
                    }
                }
                if !closed {
                    return Err("unterminated string literal".to_owned());
                }
                tokens.push(Token::String(value));
            }
            ch if ch.is_ascii_alphabetic() || ch == '_' => {
                let mut ident = String::new();
                while let Some(&next) = chars.peek() {
                    if next.is_ascii_alphanumeric() || next == '_' {
                        ident.push(next);
                        chars.next();
                    } else {
                        break;
                    }
                }
                tokens.push(Token::Ident(ident));
            }
            other => return Err(format!("unexpected character {other:?}")),
        }
    }
    Ok(tokens)
}

fn command_argument_lists(command: &str) -> Vec<Vec<String>> {
    split_safe_commands(command)
        .unwrap_or_else(|| vec![vec!["bash".into(), "-lc".into(), command.into()]])
}

fn split_safe_commands(command: &str) -> Option<Vec<Vec<String>>> {
    let chars: Vec<char> = command.chars().collect();
    let mut index = 0usize;
    let mut segments = Vec::new();
    let mut words = Vec::new();
    let mut word = String::new();
    let mut word_started = false;
    let mut quote: Option<char> = None;

    let finish_word = |word: &mut String, word_started: &mut bool, words: &mut Vec<String>| {
        if *word_started {
            words.push(std::mem::take(word));
            *word_started = false;
        }
    };

    while index < chars.len() {
        let ch = chars[index];
        if let Some(active) = quote {
            if ch == active {
                quote = None;
                index += 1;
                continue;
            }
            if active == '"' && matches!(ch, '$' | '`') {
                return None;
            }
            if ch == '\\' {
                if active == '\'' {
                    word.push(ch);
                    word_started = true;
                    index += 1;
                    continue;
                }
                index += 1;
                let next = *chars.get(index)?;
                if !matches!(next, '$' | '`' | '"' | '\\') {
                    return None;
                }
                word.push(next);
                word_started = true;
                index += 1;
                continue;
            }
            word.push(ch);
            word_started = true;
            index += 1;
            continue;
        }
        match ch {
            '\'' | '"' => {
                quote = Some(ch);
                word_started = true;
                index += 1;
            }
            '\\' => {
                index += 1;
                let next = *chars.get(index)?;
                if next == '\n' {
                    return None;
                }
                word.push(next);
                word_started = true;
                index += 1;
            }
            ' ' | '\t' => {
                finish_word(&mut word, &mut word_started, &mut words);
                index += 1;
            }
            ';' | '|' => {
                finish_word(&mut word, &mut word_started, &mut words);
                if ch == '|' && chars.get(index + 1) == Some(&'|') {
                    index += 2;
                } else {
                    index += 1;
                }
                if !words.is_empty() {
                    segments.push(std::mem::take(&mut words));
                }
            }
            '&' => {
                if chars.get(index + 1) != Some(&'&') {
                    return None;
                }
                finish_word(&mut word, &mut word_started, &mut words);
                if !words.is_empty() {
                    segments.push(std::mem::take(&mut words));
                }
                index += 2;
            }
            '\n' | '\r' | '>' | '<' | '$' | '`' | '*' | '?' | '[' | ']' | '(' | ')' | '{' | '}'
            | '~' => {
                return None;
            }
            '#' if !word_started => return None,
            other => {
                word.push(other);
                word_started = true;
                index += 1;
            }
        }
    }
    if quote.is_some() {
        return None;
    }
    finish_word(&mut word, &mut word_started, &mut words);
    if !words.is_empty() {
        segments.push(words);
    }
    if segments.is_empty() {
        return None;
    }
    for segment in &segments {
        let first = segment.first().map(String::as_str).unwrap_or_default();
        if matches!(
            first,
            "if" | "then"
                | "else"
                | "elif"
                | "fi"
                | "for"
                | "while"
                | "until"
                | "do"
                | "done"
                | "case"
                | "esac"
                | "function"
        ) || looks_like_assignment(first)
        {
            return None;
        }
    }
    Some(segments)
}

fn looks_like_assignment(value: &str) -> bool {
    let Some((name, _)) = value.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|ch| ch.is_ascii_alphabetic() || ch == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_prefix_rules_with_unions_and_validates_examples() {
        let rules = CommandRuleSet::parse(
            "default.rules",
            r#"
                # Read-only PR inspection
                prefix_rule(
                    pattern = [["gh", "git"], "status"],
                    decision = "allow",
                    justification = "status is safe",
                    match = ["gh status", "git status --short"],
                    not_match = ["gh push"],
                )
            "#,
        )
        .expect("parse rules");
        assert_eq!(rules.len(), 1);
        assert_eq!(
            command_argument_lists("git status --short"),
            vec![vec![
                "git".to_owned(),
                "status".to_owned(),
                "--short".to_owned()
            ]]
        );
        assert_eq!(
            rules.rules[0].pattern,
            vec![
                CommandPatternElement::AnyOf(vec!["gh".to_owned(), "git".to_owned()]),
                CommandPatternElement::Literal("status".to_owned()),
            ]
        );
        assert_eq!(
            rules
                .evaluate("git status --short", CommandRuleDecision::Prompt)
                .decision,
            CommandRuleDecision::Allow
        );
        assert!(
            CommandRuleSet::parse(
                "bad.rules",
                r#"prefix_rule(pattern = ["gh", "pr"], match = ["gh issue list"])"#
            )
            .is_err()
        );
    }

    #[test]
    fn strictest_matching_rule_wins() {
        let rules = CommandRuleSet::parse(
            "default.rules",
            r#"
                prefix_rule(pattern = ["git"], decision = "allow")
                prefix_rule(
                    pattern = ["git", "push"],
                    decision = "forbidden",
                    justification = "push requires a reviewed branch",
                )
                prefix_rule(pattern = ["git", "reset"], decision = "prompt")
            "#,
        )
        .unwrap();
        let forbidden = rules.evaluate("git push origin main", CommandRuleDecision::Prompt);
        assert_eq!(forbidden.decision, CommandRuleDecision::Forbidden);
        assert_eq!(
            forbidden.reason.as_deref(),
            Some("push requires a reviewed branch")
        );
        assert_eq!(
            rules
                .evaluate("git status", CommandRuleDecision::Prompt)
                .decision,
            CommandRuleDecision::Allow
        );
        assert_eq!(
            rules
                .evaluate("git reset --hard", CommandRuleDecision::Prompt)
                .decision,
            CommandRuleDecision::Prompt
        );
    }

    #[test]
    fn safe_compound_commands_require_every_segment_to_be_allowed() {
        let rules = CommandRuleSet::parse(
            "default.rules",
            r#"
                prefix_rule(pattern = ["git", "add"], decision = "allow")
                prefix_rule(pattern = ["git", "status"], decision = "allow")
            "#,
        )
        .unwrap();
        assert_eq!(
            rules
                .evaluate(
                    "git add . && git status --short",
                    CommandRuleDecision::Prompt
                )
                .decision,
            CommandRuleDecision::Allow
        );
        assert_eq!(
            rules
                .evaluate("git add . && rm -rf build", CommandRuleDecision::Prompt)
                .decision,
            CommandRuleDecision::Prompt
        );
    }

    #[test]
    fn advanced_shell_syntax_uses_the_conservative_wrapper_form() {
        let rules = CommandRuleSet::parse(
            "default.rules",
            r#"prefix_rule(pattern = ["bash", "-lc"], decision = "forbidden")"#,
        )
        .unwrap();
        assert_eq!(
            rules
                .evaluate("echo $HOME && rm -rf build", CommandRuleDecision::Prompt)
                .decision,
            CommandRuleDecision::Forbidden
        );
        assert_eq!(
            command_argument_lists("echo $HOME && rm -rf build"),
            vec![vec![
                "bash".to_owned(),
                "-lc".to_owned(),
                "echo $HOME && rm -rf build".to_owned()
            ]]
        );
        assert_eq!(
            command_argument_lists(r#"git status 'literal\value'"#),
            vec![vec![
                "git".to_owned(),
                "status".to_owned(),
                r#"literal\value"#.to_owned()
            ]]
        );
        assert_eq!(
            command_argument_lists(r#"echo "unsafe\q" && rm -rf build"#),
            vec![vec![
                "bash".to_owned(),
                "-lc".to_owned(),
                r#"echo "unsafe\q" && rm -rf build"#.to_owned()
            ]]
        );
    }
}

use std::{ops::Range, sync::OnceLock};

use eframe::egui::{self, text::LayoutJob, FontId, TextFormat};
use syntect::{
    dumps::from_binary,
    highlighting::{
        Color, HighlightState, Highlighter, RangedHighlightIterator, StyleModifier, Theme,
        ThemeItem, ThemeSettings,
    },
    parsing::{ParseState, ScopeStack, SyntaxSet},
};
use web_time::{Duration, Instant};

use crate::theme::{self, CodeColors};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Token {
    Keyword,
    Type,
    Call,
    Builtin,
    Decorator,
    Declaration,
    String,
    Number,
    Constant,
    Comment,
    Parameter,
    LanguageBinding,
    Format,
    Operator,
    Punctuation,
    Invalid,
}

const STYLES: &[(Token, &str)] = &[
    (Token::Keyword, "keyword, storage"),
    (
        Token::Type,
        "entity.name.class, entity.other.inherited-class, support.type, \
         meta.import-name.python, meta.statement.import.python meta.generic-name.python",
    ),
    (Token::Call, "variable.function, support.function"),
    (
        Token::Builtin,
        "support.function.builtin - meta.annotation, support.function.magic - meta.annotation",
    ),
    (
        Token::Decorator,
        "meta.annotation support.function, meta.annotation variable, punctuation.definition.annotation",
    ),
    (Token::Declaration, "entity.name.function"),
    (Token::String, "string, storage.type.string"),
    (Token::Number, "constant.numeric"),
    (
        Token::Constant,
        "constant.language, constant.other, variable.other.constant, \
         punctuation.section.interpolation, punctuation.definition.placeholder",
    ),
    (Token::Comment, "comment"),
    (Token::Parameter, "variable.parameter"),
    (Token::LanguageBinding, "variable.language, support.variable.magic"),
    (
        Token::Format,
        "constant.other.format-spec, constant.character.escape, storage.modifier.conversion",
    ),
    (
        Token::Operator,
        "keyword.operator - keyword.operator.logical",
    ),
    (
        Token::Punctuation,
        "punctuation.section - punctuation.section.interpolation, punctuation.separator, \
         punctuation.accessor",
    ),
    (Token::Invalid, "invalid.illegal"),
];

impl Token {
    fn color(self, colors: &CodeColors) -> egui::Color32 {
        match self {
            Self::Keyword => colors.keyword,
            Self::Type => colors.ty,
            Self::Call => colors.call,
            Self::Builtin => colors.builtin,
            Self::Decorator => colors.constant,
            Self::Declaration => colors.declaration,
            Self::String => colors.string,
            Self::Number => colors.number,
            Self::Constant => colors.constant,
            Self::Comment => colors.comment,
            Self::Parameter => colors.parameter,
            Self::LanguageBinding => colors.ty,
            Self::Format => colors.format,
            Self::Operator => colors.operator,
            Self::Punctuation => colors.punctuation,
            Self::Invalid => colors.invalid,
        }
    }
}

fn grammar() -> &'static SyntaxSet {
    static GRAMMAR: OnceLock<SyntaxSet> = OnceLock::new();
    GRAMMAR.get_or_init(|| from_binary(include_bytes!("../../../assets/python.packdump")))
}

// Classify scopes once. The synthetic foreground encodes a slot in STYLES,
// so changing the app theme does not reparse the source or its indentation.
fn scope_theme() -> &'static Theme {
    static THEME: OnceLock<Theme> = OnceLock::new();
    THEME.get_or_init(|| {
        let index_color = |index| Color {
            r: index,
            g: 0,
            b: 0,
            a: 255,
        };
        Theme {
            settings: ThemeSettings {
                foreground: Some(index_color(0)),
                ..ThemeSettings::default()
            },
            scopes: STYLES
                .iter()
                .enumerate()
                .map(|(index, (_, selectors))| ThemeItem {
                    scope: selectors.parse().expect("Python scope selectors"),
                    style: StyleModifier {
                        foreground: Some(index_color(index as u8 + 1)),
                        ..StyleModifier::default()
                    },
                })
                .collect(),
            ..Theme::default()
        }
    })
}

pub(super) struct Highlight {
    parser: ParseState,
    state: HighlightState,
    offset: usize,
    last_frame: Option<u64>,
    // Contiguous non-default tokens only. The text and its byte offsets stay
    // with the source view, including multibyte characters and newlines.
    spans: Vec<(Range<usize>, Token)>,
}

impl Highlight {
    pub(super) fn python() -> Self {
        let syntax = grammar()
            .find_syntax_by_name("Python")
            .expect("bundled Python grammar");
        let highlighter = Highlighter::new(scope_theme());
        Self {
            state: HighlightState::new(&highlighter, ScopeStack::new()),
            parser: ParseState::new(syntax),
            offset: 0,
            last_frame: None,
            spans: Vec::new(),
        }
    }

    pub(super) fn advance(&mut self, code: &str, end: usize, frame: u64, budget: Duration) -> bool {
        if self.offset >= end {
            return true;
        }
        // Sizing and drawing passes share one budget for the presented frame.
        if self.last_frame == Some(frame) {
            return false;
        }
        self.last_frame = Some(frame);
        let started = Instant::now();
        let highlighter = Highlighter::new(scope_theme());
        // Virtual blocks end at a line boundary. Feed the real newline into
        // the grammar before suspending so multiline syntax survives a scroll.
        let end = end + usize::from(code.as_bytes().get(end) == Some(&b'\n'));
        for line in code[self.offset..end].split_inclusive('\n') {
            let Ok(operations) = self.parser.parse_line(line, grammar()) else {
                // Keep the rest selectable and exportable if the grammar fails.
                self.offset = code.len();
                return true;
            };
            for (style, _, range) in
                RangedHighlightIterator::new(&mut self.state, &operations, line, &highlighter)
            {
                let Some((token, _)) = usize::from(style.foreground.r)
                    .checked_sub(1)
                    .and_then(|index| STYLES.get(index))
                else {
                    continue;
                };
                let range = self.offset + range.start..self.offset + range.end;
                if let Some((previous, _)) =
                    self.spans.last_mut().filter(|(previous, previous_token)| {
                        *previous_token == *token && previous.end == range.start
                    })
                {
                    previous.end = range.end;
                } else {
                    self.spans.push((range, *token));
                }
            }
            self.offset += line.len();
            if started.elapsed() >= budget {
                break;
            }
        }
        self.offset >= end
    }

    pub(super) fn layout(
        &self,
        code: &str,
        range: Range<usize>,
        font: FontId,
        row_height: f32,
        visuals: &egui::Visuals,
    ) -> LayoutJob {
        let colors = theme::code_colors(visuals);
        let format = TextFormat {
            font_id: font,
            color: colors.text,
            line_height: Some(row_height),
            ..Default::default()
        };
        let mut job = LayoutJob::default();
        // The visible prefix gains color as parsing catches up. The rest stays
        // selectable and uses the regular foreground while grammar state advances.
        let first = self
            .spans
            .partition_point(|(span, _)| span.end <= range.start);
        let mut cursor = range.start;
        for (span, token) in &self.spans[first..] {
            if span.start >= range.end {
                break;
            }
            let start = span.start.max(cursor);
            let end = span.end.min(range.end);
            if start > cursor {
                job.append(&code[cursor..start], 0.0, format.clone());
            }
            job.append(
                &code[start..end],
                0.0,
                TextFormat {
                    color: token.color(&colors),
                    underline: if *token == Token::Invalid {
                        egui::Stroke::new(1.0, colors.invalid)
                    } else {
                        egui::Stroke::NONE
                    },
                    ..format.clone()
                },
            );
            cursor = end;
        }
        if cursor < range.end {
            job.append(&code[cursor..range.end], 0.0, format);
        }
        job
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_highlights_multiline_strings_interpolation_and_tokens() {
        let code = "from noon import Circle\n\nclass Drawing(Scene):\n    @staticmethod\n    def construct(self):\n        \"\"\"A docstring\n        with two lines.\"\"\"\n        # Montréal\n        item = Circle(radius=1.25)\n        caption = f\"value {self.item!r:>12} {item.radius:.2f}\\n\"\n        count = len([item])\n";
        let mut highlight = Highlight::python();
        let block_end = code.find("        with two lines").unwrap() - 1;
        assert!(highlight.advance(code, block_end, 0, Duration::MAX));
        assert_eq!(highlight.offset, block_end + 1);
        assert!(highlight.advance(code, code.len(), 1, Duration::MAX));
        let has = |part: &str, expected: fn(Token) -> bool| {
            let start = code.find(part).unwrap();
            highlight
                .spans
                .iter()
                .any(|(span, token)| span.contains(&start) && expected(*token))
        };
        assert!(has("from", |token| matches!(token, Token::Keyword)));
        assert!(has("Drawing", |token| matches!(token, Token::Type)));
        assert!(has("Circle\n", |token| matches!(token, Token::Type)));
        assert!(has("Circle(radius", |token| matches!(token, Token::Call)));
        assert!(has("len([item])", |token| matches!(token, Token::Builtin)));
        assert!(has("radius=", |token| matches!(token, Token::Parameter)));
        assert!(has("construct", |token| matches!(
            token,
            Token::Declaration
        )));
        assert!(has("with two lines", |token| matches!(
            token,
            Token::Comment | Token::String
        )));
        assert!(has("Montréal", |token| matches!(token, Token::Comment)));
        assert!(has("1.25", |token| matches!(token, Token::Number)));
        assert!(has("= Circle", |token| matches!(token, Token::Operator)));
        assert!(has("staticmethod", |token| matches!(
            token,
            Token::Decorator
        )));
        assert!(has("value", |token| matches!(token, Token::String)));
        assert!(has("self.item", |token| matches!(
            token,
            Token::LanguageBinding
        )));
        assert!(has("!r:>12", |token| matches!(token, Token::Format)));
        assert!(has(">12", |token| matches!(token, Token::Format)));
        assert!(has("{item", |token| matches!(token, Token::Constant)));
        assert!(!has("item.radius", |token| matches!(token, Token::String)));
        assert!(has(".2f", |token| matches!(token, Token::Format)));
        assert!(has("\\n", |token| matches!(token, Token::Format)));

        let range = code.find("with two lines").unwrap()..code.len();
        let layout = highlight.layout(
            code,
            range.clone(),
            FontId::monospace(14.0),
            21.0,
            &egui::Visuals::dark(),
        );
        assert_eq!(layout.text, code[range]);
    }
    #[test]
    fn a_distant_block_stays_readable_until_syntax_catches_up() {
        let mut code = String::from("class Drawing(Scene):\n    def construct(self):\n");
        code.push_str(&"        # an earlier object\n".repeat(150));
        let start = code.len();
        code.push_str("        caption = \"Marseille 🐟\"\n");
        let range = start..code.len();
        let mut highlight = Highlight::python();
        let visuals = egui::Visuals::dark();
        let render = |highlight: &Highlight| {
            highlight.layout(
                &code,
                range.clone(),
                FontId::monospace(14.0),
                21.0,
                &visuals,
            )
        };

        assert!(!highlight.advance(&code, range.end, 0, Duration::ZERO));
        let offset = highlight.offset;
        assert!(!highlight.advance(&code, range.end, 0, Duration::MAX));
        assert_eq!(
            highlight.offset, offset,
            "another pass must not spend a second budget"
        );
        let pending = render(&highlight);
        assert_eq!(pending.text, code[range.clone()]);
        assert_eq!(pending.sections.len(), 1);

        assert!(highlight.advance(&code, range.end, 1, Duration::MAX));
        let ready = render(&highlight);
        assert_eq!(ready.text, pending.text);
        assert!(ready.sections.iter().any(|section| {
            let bytes = &section.byte_range;
            ready.text[bytes.start.0..bytes.end.0].contains("Marseille 🐟")
                && section.format.color == theme::code_colors(&visuals).string
        }));
    }
}

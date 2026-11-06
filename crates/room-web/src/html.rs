//! HTML that escapes by default (v1 Task 9).
//!
//! [`Html`] has two ways in: [`Html::raw`] takes only `&'static str`
//! (markup written in this crate's source), and [`Html::text`] takes any
//! value and escapes it. So nothing read from the database (persona or
//! agent text, ids, reasons, email subject and body) can reach a page
//! without passing [`escape`]: the type system has no other path. The
//! [`w!`](crate::w) macro writes literals raw and every other argument
//! escaped.

use std::fmt::{Display, Write as _};

/// `&`, `<`, `>`, `"`, `'` (and `\r`) as entities: safe in element text
/// and in quoted attribute values.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            // An SSE data line cannot carry a carriage return.
            '\r' => out.push_str("&#13;"),
            c => out.push(c),
        }
    }
    out
}

/// A page under construction.
#[derive(Debug, Default)]
pub struct Html(String);

impl Html {
    pub fn new() -> Self {
        Self::default()
    }

    /// Markup from this crate's source; never data.
    pub fn raw(&mut self, markup: &'static str) -> &mut Self {
        self.0.push_str(markup);
        self
    }

    /// Any value, escaped.
    pub fn text(&mut self, v: impl Display) -> &mut Self {
        let mut s = String::new();
        let _ = write!(s, "{v}");
        self.0.push_str(&escape(&s));
        self
    }

    /// Another escaped-by-construction fragment.
    pub fn html(&mut self, h: Html) -> &mut Self {
        self.0.push_str(&h.0);
        self
    }

    pub fn into_string(self) -> String {
        self.0
    }
}

/// `w!(h; "<p>", value, "</p>")`: string literals are written raw, every
/// other argument through [`Html::text`].
#[macro_export]
macro_rules! w {
    ($h:expr; ) => {};
    ($h:expr; $lit:literal $(, $($rest:tt)*)?) => {
        $h.raw($lit);
        $crate::w!($h; $($($rest)*)?);
    };
    ($h:expr; $e:expr $(, $($rest:tt)*)?) => {
        $h.text(&$e);
        $crate::w!($h; $($($rest)*)?);
    };
}

//! The parts of the page.

use std::fmt::Write as _;

/// The chapters so far.
#[derive(Default)]
pub struct Page(pub String);

impl Page {
    /// Starts a chapter. `id` is for links to it.
    pub fn chapter(&mut self, id: &str, title: &str, line: &str) {
        self.end();
        let _ = write!(
            self.0,
            "<section id=\"{id}\"><h2>{title}</h2><p class=\"line\">{line}</p>"
        );
    }

    /// `content`: an SVG image, or one of the functions below.
    pub fn picture(&mut self, caption: &str, content: &str) {
        let _ = write!(
            self.0,
            "<figure><figcaption>{caption}</figcaption><div class=\"card\">{content}</div></figure>"
        );
    }

    /// Ends the last chapter.
    pub fn end(&mut self) {
        if !self.0.is_empty() {
            self.0.push_str("</section>");
        }
    }
}

/// A picture in the terminal, with ANSI colors.
pub fn screen(text: &str) -> String {
    format!("<pre class=\"term\">{}</pre>", ansi(text.trim_end()))
}

/// A table of differences, which is an HTML page, with its own styles.
pub fn table(html: &str) -> String {
    let between = |start: &str, end: &str| {
        let (_, rest) = html.split_once(start).expect("a page");
        rest.split_once(end).expect("a page").0.to_owned()
    };
    let (style, body) = (between("<style>", "</style>"), between("<body>", "</body>"));
    format!(
        "<div class=\"wavesnap table\"><template shadowrootmode=\"open\">\
         <style>{style}</style>{body}</template></div>"
    )
}

/// Two images over each other, see the slider in `page.html`.
pub fn over(below: &str, above: &str) -> String {
    format!("<div class=\"over\"><div>{below}</div><div class=\"top\">{above}</div></div>")
}

/// Each character that isn't a letter gets the width of one, as fonts may lack it.
fn ansi(text: &str) -> String {
    let mut out = String::new();
    let mut classes: Vec<&str> = Vec::new();
    let mut is_open = false;
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => {
                let code: String = chars.by_ref().skip(1).take_while(|c| *c != 'm').collect();
                style(&code, &mut classes);
                if is_open {
                    out.push_str("</span>");
                }
                is_open = !classes.is_empty();
                if is_open {
                    let _ = write!(out, "<span class=\"{}\">", classes.join(" "));
                }
            }
            '<' => out.push_str("&lt;"),
            '&' => out.push_str("&amp;"),
            c if c.is_ascii() || c == '°' => out.push(c),
            c => {
                let _ = write!(out, "<i>{c}</i>");
            }
        }
    }
    if is_open {
        out.push_str("</span>");
    }
    out
}

/// Applies a code such as `1;38;5;2` to the classes of `page.html`.
fn style(code: &str, classes: &mut Vec<&'static str>) {
    // The colors of tmux.
    let code = (1..=6).fold(code.to_owned(), |code, n| {
        code.replace(&format!("38;5;{n}"), &format!("3{n}"))
    });
    for n in code.split(';') {
        let class = match n {
            "" | "0" => {
                classes.clear();
                continue;
            }
            "22" => {
                classes.retain(|c| !["dim", "bold"].contains(c));
                continue;
            }
            "24" => {
                classes.retain(|c| *c != "underlined");
                continue;
            }
            "27" => {
                classes.retain(|c| *c != "inverse");
                continue;
            }
            "39" => {
                classes.retain(|c| !["red", "green", "yellow", "blue"].contains(c));
                continue;
            }
            "1" => "bold",
            "2" => "dim",
            "4" => "underlined",
            "7" => "inverse",
            "31" => "red",
            "32" => "green",
            "33" => "yellow",
            "34" | "36" => "blue",
            _ => continue,
        };
        if !classes.contains(&class) {
            classes.push(class);
        }
    }
}

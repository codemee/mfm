//! 只由數學式組成的 `.tex`：切成一條一條公式。有一般文字的文件不處理（照原始碼顯示）。

/// 這些環境要整個交給排版元件（對齊、換行靠它們）。
const KEPT: [&str; 6] = [
    "align", "align*", "gather", "gather*", "alignat", "alignat*",
];
/// 這些環境只是外殼，取裡面的內容。
const UNWRAPPED: [&str; 4] = ["equation", "equation*", "displaymath", "math"];
/// 出現任何一個就是完整文件或含有文字排版，不是單純的數學式。
const DOCUMENT: [&str; 7] = [
    "\\documentclass",
    "\\usepackage",
    "\\begin{document}",
    "\\section",
    "\\chapter",
    "\\maketitle",
    "\\item",
];

/// 去掉註解（`%` 到行尾；`\%` 是百分號）。
fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let mut escaped = false;
        for c in line.chars() {
            if c == '%' && !escaped {
                break;
            }
            escaped = c == '\\' && !escaped;
            out.push(c);
        }
        out.push('\n');
    }
    out
}

/// 整份內容是數學式時回傳每一條的原文，否則 `None`。
///
/// 認得 `$$…$$`、`$…$`、`\[…\]`、`\(…\)` 和常見的數學環境；完全沒有這些標記時，
/// 以空行分隔，而且每一段都要像數學式（含 `\`、`^`、`_` 或 `=`）。
pub fn formulas(text: &str) -> Option<Vec<String>> {
    let text = strip_comments(text);
    if DOCUMENT.iter().any(|word| text.contains(word)) {
        return None;
    }
    let mut rest = text.trim();
    let mut out = Vec::new();
    let delimited = ["$", "\\[", "\\("].iter().any(|d| rest.starts_with(d))
        || KEPT
            .iter()
            .chain(&UNWRAPPED)
            .any(|env| rest.starts_with(&format!("\\begin{{{env}}}")));
    if !delimited {
        for part in rest.split("\n\n").map(str::trim).filter(|p| !p.is_empty()) {
            let looks_like_math = part.contains(['\\', '^', '_', '=']);
            // 中文等文字出現在公式外面，多半是說明文章
            if !looks_like_math || (!part.contains("\\text") && !part.is_ascii()) {
                return None;
            }
            out.push(part.to_owned());
        }
        return (!out.is_empty()).then_some(out);
    }
    while !rest.is_empty() {
        let (formula, after) = next(rest)?;
        if !formula.trim().is_empty() {
            out.push(formula.trim().to_owned());
        }
        rest = after.trim_start();
    }
    (!out.is_empty()).then_some(out)
}

/// 取出開頭的一條公式與剩下的部分；開頭不是數學標記時回傳 `None`。
fn next(text: &str) -> Option<(&str, &str)> {
    for (open, close) in [("$$", "$$"), ("\\[", "\\]"), ("\\(", "\\)"), ("$", "$")] {
        if let Some(body) = text.strip_prefix(open) {
            let end = body.find(close)?;
            return Some((&body[..end], &body[end + close.len()..]));
        }
    }
    for (env, keep) in KEPT
        .iter()
        .map(|e| (e, true))
        .chain(UNWRAPPED.iter().map(|e| (e, false)))
    {
        let (open, close) = (format!("\\begin{{{env}}}"), format!("\\end{{{env}}}"));
        if let Some(body) = text.strip_prefix(&open) {
            let end = body.find(&close)?;
            let after = &body[end + close.len()..];
            let formula = if keep {
                &text[..open.len() + end + close.len()]
            } else {
                &body[..end]
            };
            return Some((formula, after));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(text: &str) -> Option<Vec<String>> {
        formulas(text)
    }

    #[test]
    fn delimiters_and_environments() {
        assert_eq!(
            split("% 註解\n$$a^2$$\n\\[ b \\]\n$c$ \\(d\\)\n").unwrap(),
            ["a^2", "b", "c", "d"]
        );
        assert_eq!(
            split("\\begin{equation}\n x=1 % 說明\n\\end{equation}").unwrap(),
            ["x=1"]
        );
        let align = "\\begin{align}a &= b \\\\ c &= d\\end{align}";
        assert_eq!(split(align).unwrap(), [align]);
    }

    #[test]
    fn bare_formulas_are_separated_by_blank_lines() {
        assert_eq!(
            split("\\frac{1}{2}\n\nE = mc^2\n").unwrap(),
            ["\\frac{1}{2}", "E = mc^2"]
        );
        assert_eq!(split("50\\% = x").unwrap(), ["50\\% = x"]);
    }

    #[test]
    fn documents_and_prose_are_left_as_source() {
        assert_eq!(split("\\documentclass{article}\n$x$"), None);
        assert_eq!(split("\\section{一}\n$x$"), None);
        assert_eq!(split("$x$ 是未知數"), None);
        assert_eq!(split("這是一段說明 x = 1"), None);
        assert_eq!(split("hello world"), None);
        assert_eq!(split("% 只有註解"), None);
        assert_eq!(split("$$ 沒有結尾"), None);
    }
}

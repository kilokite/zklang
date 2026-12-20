use std::collections::BTreeMap;
use std::fs;

use crate::span::{SourceMap, Span};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    Error,
    Warning,
    Hint,
}

impl Severity {
    pub fn label_zh(self) -> &'static str {
        match self {
            Severity::Error => "错误",
            Severity::Warning => "警告",
            Severity::Hint => "提示",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Hint => "hint",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Label {
    pub span: Span,
    pub message: String,
    pub is_primary: bool,
}

#[derive(Debug, Clone)]
pub struct FixIt {
    pub title: String,
    pub span: Span,
    pub replacement: String,
}

#[derive(Debug, Clone)]
pub struct Diagnostic {
    pub code: String,
    pub severity: Severity,
    pub message: String,
    pub explanation: String,
    pub labels: Vec<Label>,
    pub suggestions: Vec<String>,
    pub fixes: Vec<FixIt>,
}

impl Diagnostic {
    pub fn error(code: impl Into<String>, message: impl Into<String>, span: Span) -> Self {
        Self {
            code: code.into(),
            severity: Severity::Error,
            message: message.into(),
            explanation: String::new(),
            labels: vec![Label {
                span,
                message: String::new(),
                is_primary: true,
            }],
            suggestions: Vec::new(),
            fixes: Vec::new(),
        }
    }

    pub fn warning(code: impl Into<String>, message: impl Into<String>, span: Span) -> Self {
        Self {
            code: code.into(),
            severity: Severity::Warning,
            message: message.into(),
            explanation: String::new(),
            labels: vec![Label {
                span,
                message: String::new(),
                is_primary: true,
            }],
            suggestions: Vec::new(),
            fixes: Vec::new(),
        }
    }

    pub fn with_primary_label(mut self, msg: impl Into<String>) -> Self {
        if let Some(lbl) = self.labels.first_mut() {
            lbl.message = msg.into();
        }
        self
    }

    pub fn with_secondary_label(mut self, span: Span, msg: impl Into<String>) -> Self {
        self.labels.push(Label {
            span,
            message: msg.into(),
            is_primary: false,
        });
        self
    }

    pub fn with_explanation(mut self, exp: impl Into<String>) -> Self {
        self.explanation = exp.into();
        self
    }

    pub fn with_suggestion(mut self, sug: impl Into<String>) -> Self {
        self.suggestions.push(sug.into());
        self
    }

    pub fn with_fix(
        mut self,
        title: impl Into<String>,
        span: Span,
        replacement: impl Into<String>,
    ) -> Self {
        self.fixes.push(FixIt {
            title: title.into(),
            span,
            replacement: replacement.into(),
        });
        self
    }

    pub fn primary_span(&self) -> Span {
        self.labels
            .iter()
            .find(|l| l.is_primary)
            .or_else(|| self.labels.first())
            .map(|l| l.span)
            .unwrap_or_else(Span::dummy)
    }

    pub fn render_human(&self, sm: &SourceMap) -> String {
        let mut out = String::new();
        let pspan = self.primary_span();
        out.push_str(&format!(
            "{} [{}]: {}\n",
            self.severity.label_zh(),
            self.code,
            self.message
        ));

        if let Some(file) = sm.get(pspan.file_id) {
            let (line, col) = file.line_col(pspan.start);
            out.push_str(&format!("  --> {}:{}:{}\n", file.name, line, col));
            out.push_str("   |\n");

            // Render labels sorted by line
            let mut sorted_labels = self.labels.clone();
            sorted_labels.sort_by_key(|l| (l.span.file_id, l.span.start));

            for lbl in &sorted_labels {
                if let Some(lf) = sm.get(lbl.span.file_id) {
                    let (l_line, l_col) = lf.line_col(lbl.span.start);
                    let (end_line, end_col) = lf.line_col(lbl.span.end.max(lbl.span.start));
                    let text = lf.line_text(l_line);
                    out.push_str(&format!("{:>3} | {}\n", l_line, text));

                    let caret_char = if lbl.is_primary { '^' } else { '-' };
                    let pad = l_col.saturating_sub(1);
                    let width = if end_line == l_line && end_col > l_col {
                        end_col - l_col
                    } else {
                        1
                    };
                    let carets: String = std::iter::repeat(caret_char).take(width.max(1)).collect();
                    let spaces: String = std::iter::repeat(' ').take(pad).collect();
                    if lbl.message.is_empty() {
                        out.push_str(&format!("   | {}{}\n", spaces, carets));
                    } else {
                        out.push_str(&format!("   | {}{} {}\n", spaces, carets, lbl.message));
                    }
                }
            }
            out.push_str("   |\n");
        }

        if !self.explanation.is_empty() {
            out.push_str("为什么报错：\n");
            for line in self.explanation.lines() {
                out.push_str(&format!("  {}\n", line));
            }
        }

        if !self.suggestions.is_empty() || !self.fixes.is_empty() {
            if !self.fixes.is_empty() {
                out.push_str("建议改法（运行 `zk fix` 可一键自动修复）：\n");
            } else {
                out.push_str("建议改法：\n");
            }
            for (idx, s) in self.suggestions.iter().enumerate() {
                out.push_str(&format!("  {}. {}\n", idx + 1, s));
            }
            for (idx, f) in self.fixes.iter().enumerate() {
                out.push_str(&format!(
                    "  [自动补丁 {}] {} -> 替换为 `{}`\n",
                    idx + 1,
                    f.title,
                    f.replacement.replace('\n', "\\n")
                ));
            }
        }

        out
    }

    pub fn to_json(&self, sm: &SourceMap) -> String {
        let pspan = self.primary_span();
        let (file_name, line, col, end_line, end_col) = if let Some(f) = sm.get(pspan.file_id) {
            let (l1, c1) = f.line_col(pspan.start);
            let (l2, c2) = f.line_col(pspan.end);
            (f.name.clone(), l1, c1, l2, c2)
        } else {
            (String::new(), 0, 0, 0, 0)
        };

        let labels_json: Vec<String> = self
            .labels
            .iter()
            .map(|l| {
                let (fnm, ll, lc) = sm
                    .get(l.span.file_id)
                    .map(|f| {
                        let (a, b) = f.line_col(l.span.start);
                        (f.name.clone(), a, b)
                    })
                    .unwrap_or_default();
                format!(
                    "{{\"file\":{},\"line\":{},\"col\":{},\"start\":{},\"end\":{},\"primary\":{},\"message\":{}}}",
                    json_str(&fnm),
                    ll,
                    lc,
                    l.span.start,
                    l.span.end,
                    l.is_primary,
                    json_str(&l.message)
                )
            })
            .collect();

        let fixes_json: Vec<String> = self
            .fixes
            .iter()
            .map(|fx| {
                let fnm = sm
                    .get(fx.span.file_id)
                    .map(|f| f.name.clone())
                    .unwrap_or_default();
                format!(
                    "{{\"title\":{},\"file\":{},\"start\":{},\"end\":{},\"replacement\":{}}}",
                    json_str(&fx.title),
                    json_str(&fnm),
                    fx.span.start,
                    fx.span.end,
                    json_str(&fx.replacement)
                )
            })
            .collect();

        let sugs_json: Vec<String> = self.suggestions.iter().map(|s| json_str(s)).collect();

        format!(
            "{{\"code\":{},\"severity\":{},\"message\":{},\"explanation\":{},\"location\":{{\"file\":{},\"line\":{},\"col\":{},\"end_line\":{},\"end_col\":{},\"start\":{},\"end\":{}}},\"labels\":[{}],\"suggestions\":[{}],\"fixes\":[{}]}}",
            json_str(&self.code),
            json_str(self.severity.as_str()),
            json_str(&self.message),
            json_str(&self.explanation),
            json_str(&file_name),
            line,
            col,
            end_line,
            end_col,
            pspan.start,
            pspan.end,
            labels_json.join(","),
            sugs_json.join(","),
            fixes_json.join(",")
        )
    }
}

pub fn render_diagnostics_json(diags: &[Diagnostic], sm: &SourceMap) -> String {
    let items: Vec<String> = diags.iter().map(|d| d.to_json(sm)).collect();
    format!("{{\"diagnostics\":[{}]}}", items.join(","))
}

pub fn has_errors(diags: &[Diagnostic]) -> bool {
    diags.iter().any(|d| d.severity == Severity::Error)
}

#[derive(Debug, Clone)]
pub struct AppliedFixSummary {
    pub file: String,
    pub applied_count: usize,
    pub titles: Vec<String>,
}

/// Apply the first non-overlapping machine-applicable fix from each diagnostic.
pub fn apply_fixes(
    sm: &SourceMap,
    diags: &[Diagnostic],
    dry_run: bool,
) -> Result<Vec<AppliedFixSummary>, String> {
    let mut by_file: BTreeMap<usize, Vec<&FixIt>> = BTreeMap::new();
    for d in diags {
        if let Some(first_fix) = d.fixes.first() {
            by_file.entry(first_fix.span.file_id).or_default().push(first_fix);
        }
    }

    let mut summaries = Vec::new();
    for (file_id, mut fixes) in by_file {
        let Some(file) = sm.get(file_id) else {
            continue;
        };
        // Sort by start desc so replacing from end preserves earlier offsets.
        fixes.sort_by(|a, b| b.span.start.cmp(&a.span.start));

        let mut content = file.content.clone();
        let mut last_start = usize::MAX;
        let mut applied_titles = Vec::new();

        for fx in fixes {
            if fx.span.end <= last_start && fx.span.end <= content.len() && fx.span.start <= fx.span.end {
                content.replace_range(fx.span.start..fx.span.end, &fx.replacement);
                last_start = fx.span.start;
                applied_titles.push(fx.title.clone());
            }
        }

        if !applied_titles.is_empty() {
            if !dry_run {
                fs::write(&file.path, &content)
                    .map_err(|e| format!("无法写入修复后的文件 {}: {}", file.name, e))?;
            }
            summaries.push(AppliedFixSummary {
                file: file.name.clone(),
                applied_count: applied_titles.len(),
                titles: applied_titles,
            });
        }
    }
    Ok(summaries)
}

pub fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

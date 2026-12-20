use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Span {
    pub file_id: usize,
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn new(file_id: usize, start: usize, end: usize) -> Self {
        Self { file_id, start, end }
    }

    pub fn merge(self, other: Span) -> Span {
        Span {
            file_id: self.file_id,
            start: self.start.min(other.start),
            end: self.end.max(other.end),
        }
    }

    pub fn dummy() -> Self {
        Self {
            file_id: 0,
            start: 0,
            end: 0,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SourceFile {
    pub path: PathBuf,
    pub name: String,
    pub content: String,
    line_starts: Vec<usize>,
}

impl SourceFile {
    pub fn new(path: PathBuf, content: String) -> Self {
        let name = path.to_string_lossy().to_string();
        let mut line_starts = vec![0];
        for (i, b) in content.bytes().enumerate() {
            if b == b'\n' {
                line_starts.push(i + 1);
            }
        }
        Self {
            path,
            name,
            content,
            line_starts,
        }
    }

    /// 1-based (line, col) where col counts UTF-8 scalar values.
    pub fn line_col(&self, offset: usize) -> (usize, usize) {
        let clamped = offset.min(self.content.len());
        let line_idx = match self.line_starts.binary_search(&clamped) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let line_start = self.line_starts[line_idx];
        let mut safe_end = clamped;
        while safe_end > line_start && !self.content.is_char_boundary(safe_end) {
            safe_end -= 1;
        }
        let col = self.content[line_start..safe_end].chars().count() + 1;
        (line_idx + 1, col)
    }

    /// 0-based (line, utf16_col) for LSP / VS Code positions.
    pub fn line_col_utf16(&self, offset: usize) -> (usize, usize) {
        let clamped = offset.min(self.content.len());
        let line_idx = match self.line_starts.binary_search(&clamped) {
            Ok(i) => i,
            Err(i) => i.saturating_sub(1),
        };
        let line_start = self.line_starts[line_idx];
        let mut safe_end = clamped;
        while safe_end > line_start && !self.content.is_char_boundary(safe_end) {
            safe_end -= 1;
        }
        let col16 = self.content[line_start..safe_end].encode_utf16().count();
        (line_idx, col16)
    }

    /// Convert 0-based LSP (line, utf16_col) into char index within that line.
    pub fn utf16_col_to_char_idx(line_str: &str, utf16_col: usize) -> usize {
        let mut units = 0usize;
        for (ci, ch) in line_str.chars().enumerate() {
            if units >= utf16_col {
                return ci;
            }
            units += ch.len_utf16();
        }
        line_str.chars().count()
    }

    /// 1-based line number -> line text without trailing `\r\n`.
    pub fn line_text(&self, line_1based: usize) -> &str {
        if line_1based == 0 || line_1based > self.line_starts.len() {
            return "";
        }
        let start = self.line_starts[line_1based - 1];
        let end = if line_1based < self.line_starts.len() {
            self.line_starts[line_1based]
        } else {
            self.content.len()
        };
        self.content[start..end].trim_end_matches(&['\r', '\n'][..])
    }

    pub fn line_count(&self) -> usize {
        self.line_starts.len()
    }
}

#[derive(Debug, Default, Clone)]
pub struct SourceMap {
    pub files: Vec<SourceFile>,
}

impl SourceMap {
    pub fn new() -> Self {
        Self { files: Vec::new() }
    }

    pub fn add_file(&mut self, path: impl Into<PathBuf>, content: String) -> usize {
        let id = self.files.len();
        self.files.push(SourceFile::new(path.into(), content));
        id
    }

    pub fn get(&self, file_id: usize) -> Option<&SourceFile> {
        self.files.get(file_id)
    }
}

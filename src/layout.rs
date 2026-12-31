#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Layout {
    Flat,
    Directory,
    SingleFile,
}

impl Layout {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "flat" => Some(Layout::Flat),
            "directory" | "dir" => Some(Layout::Directory),
            "single-file" | "single" | "singlefile" => Some(Layout::SingleFile),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Layout::Flat => "flat",
            Layout::Directory => "directory",
            Layout::SingleFile => "single-file",
        }
    }
}

impl std::fmt::Display for Layout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_layout_from_str() {
        assert_eq!(Layout::parse("flat"), Some(Layout::Flat));
        assert_eq!(Layout::parse("directory"), Some(Layout::Directory));
        assert_eq!(Layout::parse("dir"), Some(Layout::Directory));
        assert_eq!(Layout::parse("single-file"), Some(Layout::SingleFile));
        assert_eq!(Layout::parse("unknown"), None);
    }

    #[test]
    fn test_layout_display() {
        assert_eq!(Layout::Flat.to_string(), "flat");
        assert_eq!(Layout::Directory.to_string(), "directory");
        assert_eq!(Layout::SingleFile.to_string(), "single-file");
    }
}

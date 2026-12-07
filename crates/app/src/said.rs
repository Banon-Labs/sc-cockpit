//! What a command that changes game files said: its lines, and the error that
//! stopped it, if any. The command line prints it; the dashboard shows it.

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Said {
    pub lines: Vec<String>,
    pub error: Option<String>,
}

impl Said {
    pub fn say(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }

    /// Stop with `error`.
    pub fn fail(mut self, error: impl std::fmt::Display) -> Said {
        self.error = Some(error.to_string());
        self
    }

    pub fn failed(error: impl std::fmt::Display) -> Said {
        Said::default().fail(error)
    }

    /// Lines to stdout, the error to stderr.
    pub fn print(&self) -> gtk::glib::ExitCode {
        for l in &self.lines {
            println!("{l}");
        }
        match &self.error {
            Some(e) => {
                eprintln!("{e}");
                gtk::glib::ExitCode::FAILURE
            }
            None => gtk::glib::ExitCode::SUCCESS,
        }
    }

    /// Everything as one text, the error last.
    pub fn text(&self) -> String {
        let mut t = self.lines.join("\n");
        if let Some(e) = &self.error {
            if !t.is_empty() {
                t.push('\n');
            }
            t.push_str(e);
        }
        t
    }
}

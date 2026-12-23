//! No text a Mac user or an agent reads names Windows, its programs or its keys. The literals of the whole source
//! are read here, without comments, tests, code that is only built on Windows, and the Windows half of `per_os!`.

/// One string literal: its line, the code just before it (literals left out) and what it says.
struct Lit {
    line: usize,
    before: String,
    text: String,
}

enum Tok {
    Str(usize, String),
    Char(char),
}

/// Rust source as string literals and single characters, without blanks and comments.
fn lex(src: &str) -> Vec<Tok> {
    let c: Vec<char> = src.chars().collect();
    let at = |i: usize| c.get(i).copied().unwrap_or('\0');
    let (mut i, mut line, mut out) = (0, 1, Vec::new());
    while i < c.len() {
        match c[i] {
            '\n' => line += 1,
            w if w.is_whitespace() => {}
            '/' if at(i + 1) == '/' => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            '/' if at(i + 1) == '*' => {
                let mut deep = 0;
                loop {
                    match (at(i), at(i + 1)) {
                        ('/', '*') => (deep, i) = (deep + 1, i + 2),
                        ('*', '/') => (deep, i) = (deep - 1, i + 2),
                        (x, _) => {
                            line += usize::from(x == '\n');
                            i += 1;
                        }
                    }
                    if deep == 0 || i >= c.len() {
                        break;
                    }
                }
                continue;
            }
            // r"…", r#"…"#
            'r' if matches!(at(i + 1), '"' | '#') && !at(i.wrapping_sub(1)).is_alphanumeric() && at(i.wrapping_sub(1)) != '_' => {
                let hashes = c[i + 1..].iter().take_while(|x| **x == '#').count();
                if at(i + 1 + hashes) != '"' {
                    out.push(Tok::Char('r'));
                    i += 1;
                    continue;
                }
                let from = i + 2 + hashes;
                let mut to = from;
                while !(at(to) == '"' && c[to + 1..].iter().take(hashes).filter(|x| **x == '#').count() == hashes) {
                    to += 1;
                }
                let text: String = c[from..to].iter().collect();
                out.push(Tok::Str(line, text.clone()));
                line += text.matches('\n').count();
                i = to + 1 + hashes;
                continue;
            }
            '"' => {
                let (start, mut text) = (line, String::new());
                i += 1;
                while at(i) != '"' {
                    if at(i) == '\\' {
                        i += 1;
                        if at(i) == '\n' {
                            // the line goes on after the indent
                            while at(i).is_whitespace() {
                                line += usize::from(at(i) == '\n');
                                i += 1;
                            }
                            continue;
                        }
                        text.push(if at(i) == 'n' { '\n' } else { at(i) });
                    } else {
                        line += usize::from(at(i) == '\n');
                        text.push(at(i));
                    }
                    i += 1;
                }
                out.push(Tok::Str(start, text));
            }
            // 'x', '\n', '\u{2318}' (a lifetime has no closing quote)
            '\'' => {
                let end = if at(i + 1) == '\\' { (i + 3..i + 12).find(|j| at(*j) == '\'') } else { Some(i + 2).filter(|j| at(*j) == '\'') };
                match end {
                    Some(e) => i = e,
                    None => out.push(Tok::Char('\'')),
                }
            }
            x => out.push(Tok::Char(x)),
        }
        i += 1;
    }
    out
}

/// From the opening bracket at `i` to its partner.
fn partner(t: &[Tok], mut i: usize) -> usize {
    let mut deep = 0;
    while i < t.len() {
        match t[i] {
            Tok::Char('(' | '[' | '{') => deep += 1,
            Tok::Char(')' | ']' | '}') => {
                deep -= 1;
                if deep == 0 {
                    break;
                }
            }
            _ => {}
        }
        i += 1;
    }
    i
}

/// The last token of what the attribute at `i` stands on: an item, a statement, a field or an element.
fn attributed(t: &[Tok], code: &str, mut i: usize) -> usize {
    while code[i..].starts_with("#[") {
        i = partner(t, i + 1) + 1;
    }
    // a comma ends a field or an element, not `fn f() -> Result<A, B> {`
    let head = code[i..].trim_start_matches("pub").trim_start_matches("(crate)").trim_start_matches("(super)");
    let name = head.trim_start_matches(|c: char| c.is_alphanumeric() || c == '_');
    let item = !name.starts_with(':') && ["fn", "impl", "mod", "struct", "enum", "unsafe", "extern", "use"].iter().any(|k| head.starts_with(k));
    let (mut deep, mut value) = (0, false);
    while i < t.len() {
        if let Tok::Char(c) = t[i] {
            match c {
                ';' if deep == 0 => return i,
                ',' if deep == 0 && !item => return i,
                '=' if deep == 0 => value = true,
                '(' | '[' | '{' => deep += 1,
                ')' | ']' | '}' => {
                    deep -= 1;
                    if deep < 0 {
                        return i - 1;
                    }
                    if deep == 0 && c == '}' && !value {
                        return i;
                    }
                }
                _ => {}
            }
        }
        i += 1;
    }
    i
}

/// The literals of `src` that are built on a Mac, outside tests.
fn literals(src: &str) -> Vec<Lit> {
    let t = lex(src);
    // one ASCII character per token, so that a place in the one is a place in the other
    let code: String = t.iter().map(|t| if let Tok::Char(c) = t { if c.is_ascii() { *c } else { '?' } } else { '"' }).collect();
    let mut skip = vec![false; t.len() + 1];
    let mut cut = |a: usize, b: usize| skip[a..(b + 1).min(t.len())].fill(true);
    for a in ["#[cfg(windows)]", "#[cfg(test)]", "#[test]", "#[cfg(any(windows,test))]", "#[cfg(not(any(windows,", "#[cfg(all(windows,", "#[cfg(all(test,", "#[cfg(not(target_os=\"))]"] {
        for (i, _) in code.match_indices(a) {
            cut(i, attributed(&t, &code, i));
        }
    }
    for (i, m) in code.match_indices("cfg!(windows){") {
        cut(i, partner(&t, i + m.len() - 1));
    }
    for (i, m) in code.match_indices("per_os!(") {
        let (mut deep, mut k) = (0, i + m.len());
        while !(deep == 0 && matches!(t.get(k), None | Some(Tok::Char(',')))) {
            match t[k] {
                Tok::Char('(' | '[' | '{') => deep += 1,
                Tok::Char(')' | ']' | '}') => deep -= 1,
                _ => {}
            }
            k += 1;
        }
        cut(i, k);
    }
    let lit = |(i, t): (usize, &Tok)| match t {
        Tok::Str(line, text) if !skip[i] => Some(Lit { line: *line, before: code[i.saturating_sub(40)..i].into(), text: text.clone() }),
        _ => None,
    };
    t.iter().enumerate().filter_map(lit).collect()
}

/// The Windows word in a text, if any (or the program folders are opened with there).
fn windows_word(s: &str) -> Option<&'static str> {
    if s == "explorer" {
        return Some("explorer");
    }
    const WORDS: &[&str] = &[
        "Windows", "Explorer", "taskbar", "Taskbar", "Recycle Bin", "recycle bin", "Notepad", "Task Manager", "registry", "Registry",
        "Credential Manager", "Edge", ".exe", ".dll", "NVENC", "NVIDIA", "DirectML", "Direct3D", "D3D", "Media Foundation", "PowerShell", "winget",
        "APPDATA", "Program Files", "PC", "Ctrl", "Alt", "Win+",
    ];
    let part = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    let word = |w: &&&str| {
        s.match_indices(**w).any(|(i, _)| {
            let open = w.starts_with('.') || !part(s[..i].chars().next_back());
            open && (w.ends_with('+') || !part(s[i + w.len()..].chars().next()))
        })
    };
    // C:\ and C:/, but not the // of an address
    let drive = |(i, _): (usize, &str)| {
        let b = s.as_bytes();
        i > 0 && b[i - 1].is_ascii_uppercase() && matches!(b[i + 1..], [b'\\' | b'/', ..]) && !b[i + 1..].starts_with(b"//") && !part(s[..i - 1].chars().next_back())
    };
    WORDS.iter().find(word).copied().or(s.match_indices(':').any(drive).then_some("a drive letter"))
}

/// Text that goes through a function which says it the Mac's way, and names that only code reads.
const THROUGH: &[&str] = &["hotkeys::words(", "ffpipe::missing(", "(missing(", "browser_words(format!(", "browser_words(", "var_os(", "find_exe(", "eprintln!(", "hint:"];

/// (file, part of the text, why it stays)
const ALLOWED: &[(&str, &str, &str)] = &[
    ("engine/html.rs", "Edge", "what reaches the screen goes through `browser_words`"),
    ("engine/html.rs", "The PC", "`browser_words` itself"),
    ("engine/browsers.rs", "Edge", "browsers by name, Edge among them"),
    ("engine/webpage.rs", "or Brave", "browsers by name"),
    ("ui/html_ui.rs", "Chrome, Edge, Brave", "browsers by name"),
    ("ui/app/browser_ctl.rs", "Chrome, Edge, Brave", "browsers by name"),
    ("model/effect.rs", "Edge", "the edge of a shape"),
    ("ui/bgremove_ui.rs", "Edge", "the edge of a shape"),
    ("ui/app/tools_timeline.rs", "/Edge/", "a zone of the timeline"),
    ("ui/social/profile.rs", "Mozilla/5.0", "sent to web sites"),
    ("ui/browser_ui.rs", "Ctrl+L", "the drawn browser's keys are the user's own text"),
    ("ui/cheatsheet.rs", "", "its rows are said the Mac's way as they are listed"),
    ("hotkeys.rs", "+", "how a chord is stored"),
    ("keymaps.rs", "+", "how a chord is stored"),
    ("keymaps/import.rs", "", "what another program's file says"),
    ("graphics.rs", "Mesa's", "after the Mac's own message has returned"),
    ("shell_keys.rs", "", "the registry, on Windows only"),
    ("engine/wgc.rs", "Direct3D", "built on Windows only"),
    ("engine/disc/imapi.rs", "", "built on Windows only"),
    ("engine/audio_tap/app_audio.rs", "", "built on Windows only"),
    ("media/ffpipe.rs", ".exe", "looked up without it on a Mac"),
    ("media/ytdlp.rs", ".exe", "looked up without it on a Mac"),
];

#[test]
fn no_text_names_windows() {
    fn walk(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for p in std::fs::read_dir(d).unwrap().flatten().map(|e| e.path()) {
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|e| e == "rs") {
                out.push(p);
            }
        }
    }
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut files = Vec::new();
    walk(&src, &mut files);
    let (mut bad, mut seen, mut used) = (Vec::new(), 0, vec![false; ALLOWED.len()]);
    for f in files {
        let name = f.strip_prefix(&src).unwrap().to_string_lossy().into_owned();
        // the Mac's own code names Windows' keys to translate them
        if name.contains("tests") || name.starts_with("mac/") || name == "selftest.rs" {
            continue;
        }
        for l in literals(&std::fs::read_to_string(&f).unwrap()) {
            seen += 1;
            let Some(w) = windows_word(&l.text).filter(|_| !THROUGH.iter().any(|t| l.before.ends_with(t))) else { continue };
            match ALLOWED.iter().position(|(file, part, _)| *file == name && l.text.contains(part)) {
                Some(i) => used[i] = true,
                None => bad.push(format!("{name}:{}: {w}: {}", l.line, l.text.chars().take(160).collect::<String>())),
            }
        }
    }
    assert!(seen > 10_000, "the source was read: {seen}");
    assert!(bad.is_empty(), "say these with paths::per_os! (or hotkeys::words), or allow them here:\n{}", bad.join("\n"));
    let stale: Vec<_> = ALLOWED.iter().zip(&used).filter(|(_, u)| !**u).map(|(a, _)| a.0).collect();
    assert!(stale.is_empty(), "no longer needed in ALLOWED: {stale:?}");
}

/// The reader itself: what it must see, and what it must leave out.
#[test]
fn the_reader_sees_what_a_mac_builds() {
    let src = r##"
        // "Explorer" in a comment, /* and "this" */
        #[cfg(windows)]
        fn a() -> Result<String, String> { let x = "Notepad"; Err(x.into()) }
        fn b<'a>(c: char) { if c == '"' { say("one \
            two") } }
        const D: &str = concat!("on ", per_os!(f("this PC", 1), "this Mac"), r#" "quoted" "#);
        let e = S { #[cfg(windows)] tip: "Explorer", #[cfg(target_os = "macos")] tip: "Finder" };
        #[cfg(test)]
        mod tests { fn t() { let y = "NVENC"; } }
        fn last() { "last" }
    "##;
    let texts: Vec<String> = literals(src).into_iter().map(|l| l.text).collect();
    assert_eq!(texts, ["one two", "on ", "this Mac", " \"quoted\" ", "macos", "Finder", "last"]);
    for s in ["in Explorer.", "ffmpeg.exe not found", r"C:\Videos", "D:/x", "this PC", "Alt+1", "%APPDATA%"] {
        assert!(windows_word(s).is_some(), "{s}");
    }
    for s in ["https://x", "the edge of", "PCM", "h264_nvenc", "Alternative", "file:///C", "a:b", "windows"] {
        assert!(windows_word(s).is_none(), "{s}");
    }
}

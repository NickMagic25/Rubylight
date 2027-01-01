//! Commands of an app that do nothing but open or close Steam Big Picture.
//!
//! Players write them in many ways: the bare link, `steam.exe -gamepadui`, or either behind the
//! shell's `start`. A command that does anything else too, or that isn't understood, is neither.
use super::{CLOSE_URI, OPEN_URI};

/// Whether `command` opens Big Picture and nothing else.
pub fn opens(command: &str) -> bool {
    let opener = |word: &String| matches!(word.as_str(), OPEN_URI | "-bigpicture" | "-gamepadui");
    // An option with a value of its own leaves a word that is no option, such as a game's id.
    let harmless = |word: &String| {
        word.starts_with('-') && !matches!(word.as_str(), "-applaunch" | "-shutdown")
    };
    steams_words(command).is_some_and(|words| {
        words.iter().any(opener) && words.iter().all(|word| opener(word) || harmless(word))
    })
}

/// Whether `command` closes Big Picture and nothing else. It starts a Steam that doesn't run.
pub fn closes(command: &str) -> bool {
    steams_words(command).is_some_and(|words| words == [CLOSE_URI])
}

/// What `command` passes to Steam, in lower case, or `None` where it runs anything else.
fn steams_words(command: &str) -> Option<Vec<String>> {
    // More than one command, or a shell's own language.
    if command.contains(['&', '|', ';', '<', '>', '^', '`', '$', '\n', '\r']) {
        return None;
    }
    let mut words = words(&command.to_ascii_lowercase());
    loop {
        let name = words.first()?.rsplit(['/', '\\']).next()?;
        let options = |words: &[String], mark: char| {
            words[1..]
                .iter()
                .take_while(|w| w.starts_with(mark))
                .count()
        };
        // Each of these only starts what follows it.
        let skip = match name.strip_suffix(".exe").unwrap_or(name) {
            "cmd" if words.get(1).is_some_and(|word| word == "/c") => 2,
            "sh" | "bash" if words.get(1).is_some_and(|word| word == "-c") => 2,
            // The first word may be the window's title.
            "start" if words.get(1).is_some_and(String::is_empty) => 2 + options(&words[1..], '/'),
            "start" => 1 + options(&words, '/'),
            "setsid" | "nohup" => 1 + options(&words, '-'),
            "explorer" | "xdg-open" => 1,
            "flatpak" if words.get(1).is_some_and(|word| word == "run") => {
                let app = 2 + options(&words[1..], '-');
                (words.get(app)? == "com.valvesoftware.steam").then_some(())?;
                return Some(words.split_off(app + 1));
            }
            _ => break,
        };
        words.drain(..skip);
        // A shell takes the whole command as one word too.
        if let [one] = &words[..]
            && one.contains(' ')
            && !one.ends_with("steam.exe")
        {
            words = self::words(one);
        }
    }
    if words[0].starts_with("steam://") {
        return Some(words);
    }
    let steam =
        |word: &String| matches!(word.rsplit(['/', '\\']).next(), Some("steam" | "steam.exe"));
    let program = words.iter().position(steam)?;
    // Windows also finds a program whose path has spaces and no quotes: C:\Program Files\...
    let one_path = words[0].contains([':', '%'])
        && words[..program].iter().all(|word| !word.contains('.'))
        && words[program].contains('\\')
        && !words[program].contains([':', '%']);
    if program > 0 && !one_path {
        return None;
    }
    Some(words.split_off(program + 1))
}

/// Splits at spaces outside of quotes. Quotes go, and an empty pair is a word.
fn words(command: &str) -> Vec<String> {
    let (mut words, mut word, mut quote) = (vec![], None::<String>, None);
    for c in command.chars() {
        match c {
            _ if quote == Some(c) => quote = None,
            '"' | '\'' if quote.is_none() => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            _ if c.is_whitespace() && quote.is_none() => words.extend(word.take()),
            _ => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words
        .into_iter()
        .map(|word| match word.strip_suffix('/') {
            Some(link) if link.starts_with("steam://") => link.to_owned(),
            _ => word,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn big_picture_is_opened_in_many_ways() {
        for command in [
            "steam://open/bigpicture",
            r#""steam://open/bigpicture/""#,
            "Steam://Open/BigPicture",
            r#"cmd /c start "" steam://open/bigpicture"#,
            r#"C:\Windows\System32\cmd.exe /C "start steam://open/bigpicture""#,
            r#"start "" /max "C:\Program Files (x86)\Steam\steam.exe" -bigpicture"#,
            r"C:\Program Files (x86)\Steam\steam.exe -silent -gamepadui",
            r#""%ProgramFiles(x86)%\Steam\steam.exe" steam://open/bigpicture"#,
            "explorer.exe steam://open/bigpicture",
            "setsid steam steam://open/bigpicture",
            "setsid -f /usr/bin/steam -gamepadui",
            "sh -c 'steam steam://open/bigpicture'",
            "xdg-open steam://open/bigpicture",
            "flatpak run --branch=stable com.valvesoftware.Steam -gamepadui",
        ] {
            assert!(opens(command), "{command}");
            assert!(!closes(command), "{command}");
        }
    }

    #[test]
    fn a_command_that_does_anything_else_is_none_of_them() {
        for command in [
            "",
            "start",
            "cmd /c",
            r#"cmd /c start "" steam://open/bigpicture && start "" tool.exe"#,
            "steam -gamepadui & tool",
            "steam://open/bigpicture; tool",
            // Another launcher with the same option.
            r"C:\Tools\launcher.exe -bigpicture",
            r"C:\Tools\tool.exe steam.exe -bigpicture",
            r"C:\Tools\tool C:\Steam\steam.exe -bigpicture",
            "retroarch -gamepadui",
            "tool.exe steam://open/bigpicture",
            r"C:\Steam\steam.exe -bigpicture -applaunch 570",
            "steam -gamepadui steam://rungameid/570",
            "steam://open/bigpicture tool.exe",
            "steam",
            "steam://open/games",
            "flatpak run org.example.Tool -gamepadui",
        ] {
            assert!(!opens(command), "{command}");
        }
        assert!(!closes(
            r#"steam://close/bigpicture && taskkill /im steam.exe"#
        ));
        assert!(!closes("steam steam://close/bigpicture -shutdown"));
    }

    #[test]
    fn big_picture_is_closed_in_many_ways() {
        for command in [
            " steam://close/bigpicture ",
            "STEAM://close/BigPicture",
            r#"cmd /c start "" "steam://close/bigpicture""#,
            r#""C:\Program Files (x86)\Steam\steam.exe" steam://close/bigpicture"#,
            "setsid steam steam://close/bigpicture",
        ] {
            assert!(closes(command), "{command}");
            assert!(!opens(command), "{command}");
        }
    }
}

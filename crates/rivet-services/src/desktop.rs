use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppRecord {
    pub id: String,
    pub name: String,
    pub generic_name: Option<String>,
    pub comment: Option<String>,
    pub icon: Option<String>,
    pub keywords: Vec<String>,
    pub desktop_file: PathBuf,
}

#[derive(Debug)]
enum ParsedEntry {
    Visible(AppRecord),
    Hidden(String),
}

pub fn load_applications() -> Vec<AppRecord> {
    let roots = application_roots();
    load_applications_from(&roots)
}

fn application_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
        roots.push(PathBuf::from(data_home).join("applications"));
    } else if let Some(home) = std::env::var_os("HOME") {
        roots.push(PathBuf::from(home).join(".local/share/applications"));
    }

    if let Some(data_dirs) = std::env::var_os("XDG_DATA_DIRS") {
        roots.extend(std::env::split_paths(&data_dirs).map(|dir| dir.join("applications")));
    } else {
        roots.push(PathBuf::from("/usr/local/share/applications"));
        roots.push(PathBuf::from("/usr/share/applications"));
    }
    roots
}

pub fn load_applications_from(roots: &[PathBuf]) -> Vec<AppRecord> {
    let mut seen_ids = HashSet::new();
    let mut apps = Vec::new();

    for root in roots {
        collect_desktop_files(root, root, &mut seen_ids, &mut apps);
    }

    apps.sort_by_key(|app| app.name.to_lowercase());
    apps
}

fn collect_desktop_files(
    root: &Path,
    directory: &Path,
    seen_ids: &mut HashSet<String>,
    apps: &mut Vec<AppRecord>,
) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };

    let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
    paths.sort();

    for path in paths {
        if path.is_dir() {
            collect_desktop_files(root, &path, seen_ids, apps);
        } else if path.extension().is_some_and(|ext| ext == "desktop") {
            let Some(id) = desktop_id(root, &path) else {
                continue;
            };
            if seen_ids.contains(&id) {
                continue;
            }
            if let Some(entry) = parse_desktop_file(&path, id) {
                match entry {
                    ParsedEntry::Visible(app) => {
                        seen_ids.insert(app.id.clone());
                        apps.push(app);
                    }
                    ParsedEntry::Hidden(hidden_id) => {
                        seen_ids.insert(hidden_id);
                    }
                }
            }
        }
    }
}

fn desktop_id(root: &Path, path: &Path) -> Option<String> {
    let relative = path.strip_prefix(root).ok()?;
    let parts: Vec<&str> = relative
        .components()
        .filter_map(|c| c.as_os_str().to_str())
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("-"))
}

fn parse_desktop_file(path: &Path, id: String) -> Option<ParsedEntry> {
    let content = fs::read_to_string(path).ok()?;
    parse_desktop_content(&content, id, path.to_path_buf())
}

fn parse_desktop_content(content: &str, id: String, desktop_file: PathBuf) -> Option<ParsedEntry> {
    let mut in_main_group = false;
    let mut name: Option<String> = None;
    let mut generic_name: Option<String> = None;
    let mut comment: Option<String> = None;
    let mut icon: Option<String> = None;
    let mut keywords: Vec<String> = Vec::new();
    let mut is_application = false;
    let mut hidden = false;
    let mut no_display = false;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_main_group = line == "[Desktop Entry]";
            continue;
        }
        if !in_main_group {
            continue;
        }

        if let Some((key, value)) = line.split_once('=') {
            let key = key.trim();
            let value = value.trim();
            match key {
                "Name" if !value.is_empty() => name = Some(value.to_string()),
                "GenericName" if !value.is_empty() => generic_name = Some(value.to_string()),
                "Comment" if !value.is_empty() => comment = Some(value.to_string()),
                "Icon" if !value.is_empty() => icon = Some(value.to_string()),
                "Keywords" => {
                    keywords = value
                        .split(';')
                        .map(str::trim)
                        .filter(|kw| !kw.is_empty())
                        .map(ToOwned::to_owned)
                        .collect();
                }
                "Type" => is_application = value == "Application",
                "Hidden" => hidden |= value.eq_ignore_ascii_case("true"),
                "NoDisplay" => no_display |= value.eq_ignore_ascii_case("true"),
                _ => {}
            }
        }
    }

    if !is_application {
        return None;
    }
    if hidden || no_display {
        return Some(ParsedEntry::Hidden(id));
    }

    let name = name?;
    Some(ParsedEntry::Visible(AppRecord {
        id,
        name,
        generic_name,
        comment,
        icon,
        keywords,
        desktop_file,
    }))
}

pub fn search_apps<'a>(apps: &'a [AppRecord], query: &str) -> Vec<&'a AppRecord> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return apps.iter().collect();
    }

    let mut ranked: Vec<(u8, String, &'a AppRecord)> = apps
        .iter()
        .filter_map(|app| {
            let rank = match_rank(app, &query)?;
            Some((rank, app.name.to_lowercase(), app))
        })
        .collect();

    ranked.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    ranked.into_iter().map(|(_, _, app)| app).collect()
}

fn match_rank(app: &AppRecord, query: &str) -> Option<u8> {
    let name = app.name.to_lowercase();
    if name == query {
        return Some(0);
    }
    if name.starts_with(query) {
        return Some(1);
    }
    if name.contains(query) {
        return Some(2);
    }
    if app
        .generic_name
        .as_deref()
        .is_some_and(|g| g.to_lowercase().contains(query))
    {
        return Some(3);
    }
    if app
        .keywords
        .iter()
        .any(|kw| kw.to_lowercase().contains(query))
    {
        return Some(4);
    }
    if app
        .comment
        .as_deref()
        .is_some_and(|c| c.to_lowercase().contains(query))
    {
        return Some(5);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("rivet-desktop-{label}-{nanos}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn hidden_flag_is_not_cleared_by_subsequent_nodisplay_false() {
        let content = "\
[Desktop Entry]
Type=Application
Name=SecretApp
Hidden=true
NoDisplay=false
";
        let parsed = parse_desktop_content(
            content,
            "secret.desktop".into(),
            PathBuf::from("/tmp/secret.desktop"),
        );
        assert!(matches!(parsed, Some(ParsedEntry::Hidden(id)) if id == "secret.desktop"));
    }

    #[test]
    fn parses_fields_and_ignores_other_groups() {
        let content = "\
[Desktop Entry]
Type=Application
Name=Browser
Name[fr]=Navigateur
GenericName=Web Browser
Comment=Browse the web
Icon=web-browser
Keywords=internet;http;www;

[Desktop Action new-window]
Name=New Window
NoDisplay=true
";
        let parsed = parse_desktop_content(
            content,
            "browser.desktop".into(),
            PathBuf::from("/tmp/browser.desktop"),
        );
        let Some(ParsedEntry::Visible(app)) = parsed else {
            panic!("expected visible app");
        };
        assert_eq!(app.name, "Browser");
        assert_eq!(app.generic_name.as_deref(), Some("Web Browser"));
        assert_eq!(app.comment.as_deref(), Some("Browse the web"));
        assert_eq!(app.icon.as_deref(), Some("web-browser"));
        assert_eq!(app.keywords, vec!["internet", "http", "www"]);
    }

    #[test]
    fn user_override_wins_and_can_hide_system_entry() {
        let user_dir = temp_dir("user");
        let sys_dir = temp_dir("sys");

        fs::write(
            sys_dir.join("editor.desktop"),
            "[Desktop Entry]\nType=Application\nName=System Editor\n",
        )
        .unwrap();
        fs::write(
            user_dir.join("editor.desktop"),
            "[Desktop Entry]\nType=Application\nName=User Editor\n",
        )
        .unwrap();
        fs::write(
            sys_dir.join("hidden.desktop"),
            "[Desktop Entry]\nType=Application\nName=Should Hide\n",
        )
        .unwrap();
        fs::write(
            user_dir.join("hidden.desktop"),
            "[Desktop Entry]\nType=Application\nName=Should Hide\nNoDisplay=true\n",
        )
        .unwrap();

        let apps = load_applications_from(&[user_dir.clone(), sys_dir.clone()]);
        assert_eq!(apps.len(), 1);
        assert_eq!(apps[0].name, "User Editor");

        let _ = fs::remove_dir_all(user_dir);
        let _ = fs::remove_dir_all(sys_dir);
    }

    #[test]
    fn search_ranks_name_before_keywords_and_comment() {
        let apps = vec![
            AppRecord {
                id: "notes.desktop".into(),
                name: "Notes".into(),
                generic_name: None,
                comment: Some("Write terminal commands down".into()),
                icon: None,
                keywords: vec![],
                desktop_file: PathBuf::from("notes.desktop"),
            },
            AppRecord {
                id: "kitty.desktop".into(),
                name: "Kitty".into(),
                generic_name: Some("Terminal Emulator".into()),
                comment: None,
                icon: None,
                keywords: vec!["shell".into()],
                desktop_file: PathBuf::from("kitty.desktop"),
            },
            AppRecord {
                id: "term.desktop".into(),
                name: "Terminal".into(),
                generic_name: None,
                comment: None,
                icon: None,
                keywords: vec![],
                desktop_file: PathBuf::from("term.desktop"),
            },
        ];

        let results: Vec<&str> = search_apps(&apps, "term")
            .into_iter()
            .map(|a| a.name.as_str())
            .collect();
        assert_eq!(results, vec!["Terminal", "Kitty", "Notes"]);
    }
}

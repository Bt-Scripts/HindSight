use std::cmp::Ordering;

const SHELL_CLASSES: [&str; 5] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
];

const EXE_SUFFIXES: [&str; 8] = [
    "-Win64-Shipping",
    "-Win32-Shipping",
    "-WinGDK-Shipping",
    "-Shipping",
    "_x64",
    "_x86",
    "-x64",
    "-x86",
];

const FALLBACK_NAME: &str = "Application";
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
const WS_EX_APPWINDOW: u32 = 0x0004_0000;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowTraits {
    pub visible: bool,
    pub cloaked: bool,
    pub ex_style: u32,
    pub root_owner: bool,
    pub has_title: bool,
    pub width: i32,
    pub height: i32,
    pub own_process: bool,
    pub class: String,
}

pub fn is_capturable(traits: &WindowTraits) -> bool {
    traits.visible
        && !traits.cloaked
        && traits.root_owner
        && traits.width > 0
        && traits.height > 0
        && !is_shell_class(&traits.class)
}

pub fn is_listable(traits: &WindowTraits) -> bool {
    is_capturable(traits) && traits.has_title && !traits.own_process && !is_tool_window(traits)
}

fn is_tool_window(traits: &WindowTraits) -> bool {
    traits.ex_style & WS_EX_TOOLWINDOW != 0 && traits.ex_style & WS_EX_APPWINDOW == 0
}

fn is_shell_class(class: &str) -> bool {
    SHELL_CLASSES.contains(&class)
}

pub fn exe_key(exe: &str) -> String {
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe);
    let lower = name.trim().to_lowercase();
    match lower.strip_suffix(".exe") {
        Some(stem) => stem.to_string(),
        None => lower,
    }
}

pub fn exe_matches(candidate: &str, wanted: &str) -> bool {
    let wanted = exe_key(wanted);
    !wanted.is_empty() && exe_key(candidate) == wanted
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Candidate<'a> {
    pub title: &'a str,
    pub area: i64,
}

pub fn choose_window(candidates: &[Candidate<'_>], title: &str) -> Option<usize> {
    let exact = |c: &Candidate<'_>| !title.is_empty() && c.title == title;
    candidates
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| exact(a).cmp(&exact(b)).then(a.area.cmp(&b.area)))
        .map(|(index, _)| index)
}

pub fn display_name(exe: &str, title: &str) -> String {
    let name = exe.rsplit(['\\', '/']).next().unwrap_or(exe).trim();
    let stem = strip_suffix_ignore_case(name, ".exe");
    let trimmed = EXE_SUFFIXES
        .iter()
        .fold(stem, |acc, suffix| strip_suffix_ignore_case(acc, suffix))
        .trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    match title.trim() {
        "" => FALLBACK_NAME.to_string(),
        title => title.to_string(),
    }
}

fn strip_suffix_ignore_case<'a>(text: &'a str, suffix: &str) -> &'a str {
    let Some(split) = text.len().checked_sub(suffix.len()) else {
        return text;
    };
    match text.get(split..) {
        Some(tail) if split > 0 && tail.eq_ignore_ascii_case(suffix) => &text[..split],
        _ => text,
    }
}

pub fn compare_titles(a: &str, b: &str) -> Ordering {
    a.to_lowercase()
        .cmp(&b.to_lowercase())
        .then_with(|| a.cmp(b))
}

pub fn assign_indices(positions: &[(i32, i32)]) -> Vec<u32> {
    let mut order: Vec<usize> = (0..positions.len()).collect();
    order.sort_by_key(|&i| positions[i]);
    let mut indices = vec![0; positions.len()];
    for (rank, &i) in order.iter().enumerate() {
        indices[i] = rank as u32 + 1;
    }
    indices
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_window() -> WindowTraits {
        WindowTraits {
            visible: true,
            cloaked: false,
            ex_style: 0,
            root_owner: true,
            has_title: true,
            width: 800,
            height: 600,
            own_process: false,
            class: "Chrome_WidgetWin_1".into(),
        }
    }

    #[test]
    fn ordinary_app_window_is_listed() {
        assert!(is_listable(&app_window()));
    }

    #[test]
    fn filter_rejects_each_disqualifier() {
        let cases = [
            WindowTraits {
                visible: false,
                ..app_window()
            },
            WindowTraits {
                cloaked: true,
                ..app_window()
            },
            WindowTraits {
                root_owner: false,
                ..app_window()
            },
            WindowTraits {
                has_title: false,
                ..app_window()
            },
            WindowTraits {
                width: 0,
                ..app_window()
            },
            WindowTraits {
                height: 0,
                ..app_window()
            },
            WindowTraits {
                own_process: true,
                ..app_window()
            },
            WindowTraits {
                ex_style: WS_EX_TOOLWINDOW,
                ..app_window()
            },
            WindowTraits {
                class: "Shell_TrayWnd".into(),
                ..app_window()
            },
            WindowTraits {
                class: "Progman".into(),
                ..app_window()
            },
            WindowTraits {
                class: "Windows.UI.Core.CoreWindow".into(),
                ..app_window()
            },
        ];
        for case in cases {
            assert!(!is_listable(&case), "{case:?}");
        }
    }

    #[test]
    fn tool_window_with_app_window_style_is_listed() {
        let traits = WindowTraits {
            ex_style: WS_EX_TOOLWINDOW | WS_EX_APPWINDOW,
            ..app_window()
        };
        assert!(is_listable(&traits));
    }

    #[test]
    fn capture_candidates_may_be_untitled_or_our_own() {
        let traits = WindowTraits {
            has_title: false,
            own_process: true,
            ex_style: WS_EX_TOOLWINDOW,
            ..app_window()
        };
        assert!(is_capturable(&traits));
        assert!(!is_listable(&traits));
    }

    #[test]
    fn exe_matching_ignores_case_path_and_extension() {
        assert!(exe_matches(
            r"C:\Games\VALORANT-Win64-Shipping.exe",
            "valorant-win64-shipping.EXE"
        ));
        assert!(exe_matches("game.exe", "Game"));
        assert!(exe_matches("C:/x/Game.EXE", "game.exe"));
        assert!(!exe_matches("game2.exe", "game.exe"));
        assert!(!exe_matches("game.exe", ""));
    }

    #[test]
    fn choice_prefers_exact_title_then_largest_area() {
        let windows = [
            Candidate {
                title: "Launcher",
                area: 400,
            },
            Candidate {
                title: "Game",
                area: 100,
            },
            Candidate {
                title: "Overlay",
                area: 900,
            },
        ];
        assert_eq!(choose_window(&windows, "Game"), Some(1));
        assert_eq!(choose_window(&windows, "Renamed"), Some(2));
        assert_eq!(choose_window(&windows, ""), Some(2));
        assert_eq!(choose_window(&[], "Game"), None);
    }

    #[test]
    fn display_name_strips_build_suffixes() {
        assert_eq!(
            display_name("VALORANT-Win64-Shipping.exe", "VALORANT"),
            "VALORANT"
        );
        assert_eq!(
            display_name(r"C:\x\FortniteClient-Win64-Shipping.exe", ""),
            "FortniteClient"
        );
        assert_eq!(display_name("obs64.exe", ""), "obs64");
        assert_eq!(display_name("Game_x64.EXE", ""), "Game");
        assert_eq!(
            display_name("chrome.exe", "Inbox - Google Chrome"),
            "chrome"
        );
    }

    #[test]
    fn display_name_falls_back_to_title_then_generic() {
        assert_eq!(display_name("", "My Game"), "My Game");
        assert_eq!(display_name("-Shipping.exe", " "), "-Shipping");
        assert_eq!(display_name(" ", " "), FALLBACK_NAME);
    }

    #[test]
    fn titles_sort_case_insensitively() {
        let mut titles = vec!["beta", "Alpha", "alpha", "Gamma"];
        titles.sort_by(|a, b| compare_titles(a, b));
        assert_eq!(titles, ["Alpha", "alpha", "beta", "Gamma"]);
    }

    #[test]
    fn monitors_are_indexed_left_to_right_from_one() {
        let positions = [(1920, 0), (-2560, -200), (0, 0)];
        assert_eq!(assign_indices(&positions), vec![3, 1, 2]);
        assert_eq!(assign_indices(&[(0, 1080), (0, 0)]), vec![2, 1]);
        assert!(assign_indices(&[]).is_empty());
    }
}

pub fn workspace_label(paths: &[&str]) -> String {
    let mut names: Vec<String> = Vec::new();
    for raw in paths {
        let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
        let trimmed = cleaned.trim_end_matches('/');
        let base = if trimmed.is_empty() {
            if cleaned.contains('/') { "/" } else { "" }
        } else {
            trimmed.rsplit('/').next().unwrap_or("")
        };
        if !base.is_empty() {
            names.push(base.to_string());
        }
    }
    let Some(first) = names.first() else {
        return "No folder".to_string();
    };
    let extra = names.len() - 1;
    if extra == 0 {
        first.clone()
    } else {
        format!("{first} +{extra}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_paths_yield_no_folder() {
        assert_eq!(workspace_label(&[]), "No folder");
        assert_eq!(workspace_label(&[""]), "No folder");
        assert_eq!(workspace_label(&["", "/"]).as_str(), "/");
    }

    #[test]
    fn single_folder_basename() {
        assert_eq!(workspace_label(&["/home/user/project"]), "project");
        assert_eq!(workspace_label(&["relative/dir/app"]), "app");
        assert_eq!(workspace_label(&["/home/user/project/"]), "project");
        assert_eq!(workspace_label(&["/home/user/project///"]), "project");
    }

    #[test]
    fn additional_folders_are_counted() {
        assert_eq!(
            workspace_label(&["/a/one", "/b/two", "/c/three"]),
            "one +2"
        );
        assert_eq!(workspace_label(&["/a/one", "/b/two"]), "one +1");
    }

    #[test]
    fn root_and_trailing_slashes() {
        assert_eq!(workspace_label(&["/"]), "/");
        assert_eq!(workspace_label(&["///"]), "/");
        assert_eq!(workspace_label(&["/", "/tmp/x"]), "/ +1");
        assert_eq!(workspace_label(&["/tmp/x/", "/"]), "x +1");
    }

    #[test]
    fn control_characters_are_stripped() {
        assert_eq!(workspace_label(&["/a/na\u{0}me\n"]), "name");
        assert_eq!(workspace_label(&["/a/\u{7}proj\tect"]), "project");
        assert_eq!(workspace_label(&["/\u{0}/"]), "/");
    }

    #[test]
    fn invalid_entries_are_skipped() {
        assert_eq!(workspace_label(&["", "/a/b"]), "b");
        assert_eq!(workspace_label(&["", "/a/b", ""]), "b");
        assert_eq!(workspace_label(&["/a/b", "", "/c/d"]), "b +1");
    }
}

use clipboard::ClipboardFile;

/// The list of the files that the viewer has copied, as long as nothing else was copied after them. Only the
/// connection manager holds them on the Windows clipboard, and a Linux viewer does not announce them again
/// when another one takes its place. An outdated list must not be told: it would replace what is there now.
/// So the list waits for a manager here and not in the queue.
#[derive(Default)]
pub(super) struct ViewerFiles {
    list: Option<ClipboardFile>,
    has_manager: bool,
}

impl ViewerFiles {
    /// Whether a manager has begun to exchange files, and nothing is known of its end.
    pub(super) fn has_manager(&self) -> bool {
        self.has_manager
    }

    pub(super) fn viewer_says(&mut self, clip: &ClipboardFile) {
        match clip {
            ClipboardFile::FormatList { .. } => self.list = Some(clip.clone()),
            ClipboardFile::TryEmpty => self.list = None,
            _ => {}
        }
    }

    /// Returns the list if the manager is new and has to be told.
    pub(super) fn manager_says(&mut self, clip: &ClipboardFile) -> Option<ClipboardFile> {
        if matches!(clip, ClipboardFile::FormatList { .. } | ClipboardFile::TryEmpty) {
            // Somebody else has copied files.
            self.list = None;
        }
        let is_new = !std::mem::replace(&mut self.has_manager, true);
        self.list.clone().filter(|_| is_new)
    }

    /// Text or a picture was copied, here or at the viewer. Returns whether the viewer had copied files.
    pub(super) fn are_replaced(&mut self) -> bool {
        self.list.take().is_some()
    }

    pub(super) fn manager_is_lost(&mut self) {
        self.has_manager = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(id: i32) -> ClipboardFile {
        ClipboardFile::FormatList { format_list: vec![(id, "FileGroupDescriptorW".to_owned())] }
    }

    /// A manager begins with this.
    fn told_to_a_new_manager(files: &mut ViewerFiles) -> Option<i32> {
        match files.manager_says(&ClipboardFile::MonitorReady) {
            Some(ClipboardFile::FormatList { format_list }) => Some(format_list[0].0),
            None => None,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn every_new_manager_learns_which_files_the_viewer_has_copied() {
        let mut files = ViewerFiles::default();
        assert!(!files.has_manager());
        // Copied before the first manager, with one, and while there is none.
        files.viewer_says(&list(1));
        assert_eq!(told_to_a_new_manager(&mut files), Some(1));
        assert!(files.has_manager());
        assert_eq!(told_to_a_new_manager(&mut files), None, "once is enough");
        files.viewer_says(&list(2));
        for _ in 0..2 {
            files.manager_is_lost();
            assert!(!files.has_manager());
            assert_eq!(told_to_a_new_manager(&mut files), Some(2));
        }
        files.manager_is_lost();
        files.viewer_says(&list(3));
        assert_eq!(told_to_a_new_manager(&mut files), Some(3));
    }

    #[test]
    fn files_do_not_replace_what_was_copied_after_them() {
        let later: [fn(&mut ViewerFiles); 4] = [
            |files| { files.are_replaced(); },
            |files| files.viewer_says(&ClipboardFile::TryEmpty),
            |files| assert!(files.manager_says(&ClipboardFile::TryEmpty).is_none()),
            |files| assert!(files.manager_says(&list(9)).is_none()),
        ];
        for copy in later {
            // Before the first manager.
            let mut files = ViewerFiles::default();
            files.viewer_says(&list(1));
            copy(&mut files);
            assert_eq!(told_to_a_new_manager(&mut files), None);
            // Before and after a manager is lost.
            for is_lost_first in [false, true] {
                files.viewer_says(&list(1));
                if is_lost_first {
                    files.manager_is_lost();
                }
                copy(&mut files);
                files.manager_is_lost();
                assert_eq!(told_to_a_new_manager(&mut files), None);
            }
        }
    }
}

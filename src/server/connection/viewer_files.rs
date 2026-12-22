use clipboard::ClipboardFile;

/// The list of the files that the viewer has copied, as long as nothing else was copied after them. Only the
/// connection manager holds them on the Windows clipboard, and a Linux viewer does not announce them again
/// when another one takes its place. An outdated list must not be told: it would replace what is there now.
#[derive(Default)]
pub(super) struct ViewerFiles {
    list: Option<ClipboardFile>,
    is_lost: bool,
}

impl ViewerFiles {
    /// The viewer says this, and a manager hears it, be it later.
    pub(super) fn viewer_says(&mut self, clip: &ClipboardFile) {
        match clip {
            ClipboardFile::FormatList { .. } => {
                self.list = Some(clip.clone());
                self.is_lost = false;
            }
            ClipboardFile::TryEmpty => self.list = None,
            _ => {}
        }
    }

    /// The manager says this: somebody else has copied files.
    pub(super) fn manager_says(&mut self, clip: &ClipboardFile) {
        if matches!(clip, ClipboardFile::FormatList { .. } | ClipboardFile::TryEmpty) {
            self.list = None;
        }
    }

    /// Text or a picture was copied, here or at the viewer.
    pub(super) fn are_replaced(&mut self) {
        self.list = None;
    }

    pub(super) fn manager_is_lost(&mut self) {
        self.is_lost = true;
    }

    /// What a new manager has to be told, once.
    pub(super) fn take_lost(&mut self) -> Option<ClipboardFile> {
        std::mem::take(&mut self.is_lost).then(|| self.list.clone()).flatten()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(id: i32) -> ClipboardFile {
        ClipboardFile::FormatList { format_list: vec![(id, "FileGroupDescriptorW".to_owned())] }
    }

    fn id(clip: Option<ClipboardFile>) -> Option<i32> {
        match clip {
            Some(ClipboardFile::FormatList { format_list }) => Some(format_list[0].0),
            None => None,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn every_new_manager_learns_which_files_the_viewer_has_copied() {
        let mut files = ViewerFiles::default();
        files.viewer_says(&list(1));
        files.viewer_says(&list(2));
        files.manager_says(&ClipboardFile::FormatListResponse { msg_flags: 1 });
        assert_eq!(id(files.take_lost()), None, "this manager knows them");
        for _ in 0..2 {
            files.manager_is_lost();
            files.manager_says(&ClipboardFile::MonitorReady);
            assert_eq!(id(files.take_lost()), Some(2));
            assert_eq!(id(files.take_lost()), None, "once is enough");
        }
        // What is copied while there is no manager waits for the next one by itself.
        files.manager_is_lost();
        files.viewer_says(&list(3));
        assert_eq!(id(files.take_lost()), None);
    }

    #[test]
    fn files_do_not_replace_what_was_copied_after_them() {
        let later: [fn(&mut ViewerFiles); 4] = [
            |files| files.are_replaced(),
            |files| files.viewer_says(&ClipboardFile::TryEmpty),
            |files| files.manager_says(&ClipboardFile::TryEmpty),
            |files| files.manager_says(&list(9)),
        ];
        for copy in later {
            for is_lost_first in [false, true] {
                let mut files = ViewerFiles::default();
                files.viewer_says(&list(1));
                if is_lost_first {
                    files.manager_is_lost();
                    copy(&mut files);
                } else {
                    copy(&mut files);
                    files.manager_is_lost();
                }
                assert_eq!(id(files.take_lost()), None);
            }
        }
    }
}

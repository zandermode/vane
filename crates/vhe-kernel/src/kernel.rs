//! Browser kernel: tab lifecycle, navigation history and frame output.
//!
//! [`BrowserKernel`] owns every tab's retained [`RenderSession`], the per-tab
//! navigation history, the active-tab selection and the viewport. It is the
//! platform-independent core a browser process (or an OS user-space app) drives
//! through plain Rust calls: open/navigate/back/forward/reload/close and
//! `render_active`/`present_active`. It performs no drawing of its own; the
//! rasterised canvas is converted to a BGRA [`Frame`] and delivered to a
//! [`FrameSink`] in the Vantheor OS compositor protocol.

use crate::frame::{Frame, FrameError, FrameSink, encode_frame};
use crate::session::RenderSession;

/// Stable identifier for one tab.
pub type TabId = u64;

/// One entry in a tab's navigation history.
#[derive(Clone, Debug, PartialEq, Eq)]
struct HistoryEntry {
    url: String,
    title: String,
    source: String,
}

/// One open tab with its retained session and history.
pub struct Tab {
    id: TabId,
    history: Vec<HistoryEntry>,
    index: usize,
    session: RenderSession,
}

impl Tab {
    pub fn id(&self) -> TabId {
        self.id
    }

    pub fn url(&self) -> &str {
        &self.history[self.index].url
    }

    pub fn title(&self) -> &str {
        &self.history[self.index].title
    }

    pub fn can_go_back(&self) -> bool {
        self.index > 0
    }

    pub fn can_go_forward(&self) -> bool {
        self.index + 1 < self.history.len()
    }

    /// Number of entries in the navigation history.
    pub fn history_len(&self) -> usize {
        self.history.len()
    }

    pub fn session(&self) -> &RenderSession {
        &self.session
    }

    pub fn session_mut(&mut self) -> &mut RenderSession {
        &mut self.session
    }

    /// Rasterises the current document into a compositor-ready frame.
    pub fn frame(&self) -> Result<Frame, FrameError> {
        let canvas = self.session.canvas();
        Frame::from_rgb(canvas.width(), canvas.height(), canvas.pixels())
    }
}

/// Owns all tabs and decides which one is active.
pub struct BrowserKernel {
    tabs: Vec<Tab>,
    next_id: TabId,
    active: Option<TabId>,
    viewport_width: u32,
    viewport_height: u32,
    window: u16,
}

impl BrowserKernel {
    /// Creates an empty kernel rendering into `window` at `width` × `height`.
    pub fn new(window: u16, width: u32, height: u32) -> Self {
        Self {
            tabs: Vec::new(),
            next_id: 1,
            active: None,
            viewport_width: width,
            viewport_height: height,
            window,
        }
    }

    /// OS window id stamped on every outgoing frame.
    pub fn window(&self) -> u16 {
        self.window
    }

    pub fn viewport(&self) -> (u32, u32) {
        (self.viewport_width, self.viewport_height)
    }

    /// Resizes every retained session to the new viewport.
    pub fn set_viewport(&mut self, width: u32, height: u32) {
        self.viewport_width = width;
        self.viewport_height = height;
        for tab in &mut self.tabs {
            tab.session.set_viewport(width, height);
        }
    }

    /// Opens a tab, makes it active and returns its id.
    pub fn open_tab(
        &mut self,
        url: impl Into<String>,
        title: impl Into<String>,
        source: &str,
    ) -> TabId {
        let id = self.next_id;
        self.next_id += 1;
        let entry = HistoryEntry {
            url: url.into(),
            title: title.into(),
            source: source.to_owned(),
        };
        let session = RenderSession::new(source, "", self.viewport_width, self.viewport_height);
        self.tabs.push(Tab {
            id,
            history: vec![entry],
            index: 0,
            session,
        });
        self.active = Some(id);
        id
    }

    pub fn tabs(&self) -> impl Iterator<Item = &Tab> {
        self.tabs.iter()
    }

    pub fn tab(&self, id: TabId) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }

    pub fn tab_mut(&mut self, id: TabId) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|tab| tab.id == id)
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn active_tab_id(&self) -> Option<TabId> {
        self.active
    }

    pub fn active_tab(&self) -> Option<&Tab> {
        self.active.and_then(|id| self.tab(id))
    }

    /// Makes `id` active. Returns `false` when the tab does not exist.
    pub fn activate(&mut self, id: TabId) -> bool {
        if self.tab(id).is_some() {
            self.active = Some(id);
            true
        } else {
            false
        }
    }

    /// Closes `id`. When it was active, the neighbour to the left (or the new
    /// first tab) becomes active. Returns `false` when the tab does not exist.
    pub fn close_tab(&mut self, id: TabId) -> bool {
        let Some(position) = self.tabs.iter().position(|tab| tab.id == id) else {
            return false;
        };
        self.tabs.remove(position);
        if self.active == Some(id) {
            self.active = self
                .tabs
                .get(position.saturating_sub(1))
                .or_else(|| self.tabs.first())
                .map(|tab| tab.id);
        }
        true
    }

    /// Pushes a new history entry and rebuilds the session for `source`.
    /// Forward entries are discarded, matching normal navigation. Returns
    /// `false` when the tab does not exist.
    pub fn navigate(
        &mut self,
        id: TabId,
        url: impl Into<String>,
        title: impl Into<String>,
        source: &str,
    ) -> bool {
        let (width, height) = (self.viewport_width, self.viewport_height);
        let Some(tab) = self.tab_mut(id) else {
            return false;
        };
        tab.history.truncate(tab.index + 1);
        tab.history.push(HistoryEntry {
            url: url.into(),
            title: title.into(),
            source: source.to_owned(),
        });
        tab.index = tab.history.len() - 1;
        tab.session = RenderSession::new(source, "", width, height);
        true
    }

    /// Steps back one history entry. Returns `false` at the start of history.
    pub fn go_back(&mut self, id: TabId) -> bool {
        let (width, height) = (self.viewport_width, self.viewport_height);
        let Some(tab) = self.tab_mut(id) else {
            return false;
        };
        if tab.index == 0 {
            return false;
        }
        tab.index -= 1;
        let source = tab.history[tab.index].source.clone();
        tab.session = RenderSession::new(&source, "", width, height);
        true
    }

    /// Steps forward one history entry. Returns `false` at the end of history.
    pub fn go_forward(&mut self, id: TabId) -> bool {
        let (width, height) = (self.viewport_width, self.viewport_height);
        let Some(tab) = self.tab_mut(id) else {
            return false;
        };
        if tab.index + 1 >= tab.history.len() {
            return false;
        }
        tab.index += 1;
        let source = tab.history[tab.index].source.clone();
        tab.session = RenderSession::new(&source, "", width, height);
        true
    }

    /// Re-renders the current history entry from its original source.
    pub fn reload(&mut self, id: TabId) -> bool {
        let (width, height) = (self.viewport_width, self.viewport_height);
        let Some(tab) = self.tab_mut(id) else {
            return false;
        };
        let source = tab.history[tab.index].source.clone();
        tab.session = RenderSession::new(&source, "", width, height);
        true
    }

    /// Rasterises one tab, if it exists.
    pub fn render(&self, id: TabId) -> Option<Result<Frame, FrameError>> {
        self.tab(id).map(Tab::frame)
    }

    /// Rasterises the active tab, if there is one.
    pub fn render_active(&self) -> Option<Result<Frame, FrameError>> {
        self.active_tab().map(Tab::frame)
    }

    /// Encodes the active tab into compositor fragments. `Ok(None)` means no
    /// tab is active.
    pub fn encode_active(&self) -> Result<Option<Vec<Vec<u8>>>, FrameError> {
        match self.render_active() {
            Some(frame) => Ok(Some(encode_frame(self.window, &frame?)?)),
            None => Ok(None),
        }
    }

    /// Renders the active tab and hands the frame to `sink`. `Ok(false)` means
    /// no tab is active.
    pub fn present_active(&self, sink: &mut impl FrameSink) -> Result<bool, FrameError> {
        match self.render_active() {
            Some(frame) => {
                sink.present(self.window, &frame?)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE_ONE: &str = "<body><h1>one</h1><p>first page</p></body>";
    const PAGE_TWO: &str = "<body><h1>two</h1><p>second page</p></body>";

    struct RecordingSink {
        frames: Vec<(u16, u16, u16, u32)>,
    }

    impl FrameSink for RecordingSink {
        fn present(&mut self, window: u16, frame: &Frame) -> Result<(), FrameError> {
            self.frames
                .push((window, frame.width, frame.height, frame.checksum()));
            Ok(())
        }
    }

    #[test]
    fn opening_tabs_activates_the_newest() {
        let mut kernel = BrowserKernel::new(4, 320, 200);
        let first = kernel.open_tab("https://a.example/", "A", PAGE_ONE);
        let second = kernel.open_tab("https://b.example/", "B", PAGE_TWO);
        assert_eq!(kernel.tab_count(), 2);
        assert_eq!(kernel.active_tab_id(), Some(second));
        assert!(kernel.activate(first));
        assert_eq!(kernel.active_tab().unwrap().title(), "A");
    }

    #[test]
    fn navigation_back_and_forward_rebuilds_sessions() {
        let mut kernel = BrowserKernel::new(1, 320, 200);
        let id = kernel.open_tab("https://a.example/", "A", PAGE_ONE);
        assert!(kernel.navigate(id, "https://b.example/", "B", PAGE_TWO));
        let tab = kernel.tab(id).unwrap();
        assert_eq!(tab.url(), "https://b.example/");
        assert_eq!(tab.history_len(), 2);
        assert!(tab.can_go_back());

        assert!(kernel.go_back(id));
        assert_eq!(kernel.tab(id).unwrap().title(), "A");
        assert!(kernel.tab(id).unwrap().can_go_forward());

        assert!(kernel.go_forward(id));
        assert_eq!(kernel.tab(id).unwrap().title(), "B");

        // Navigating after going back discards the forward entry.
        assert!(kernel.go_back(id));
        assert!(kernel.navigate(id, "https://c.example/", "C", PAGE_TWO));
        assert_eq!(kernel.tab(id).unwrap().history_len(), 2);
        assert!(!kernel.tab(id).unwrap().can_go_forward());
    }

    #[test]
    fn closing_the_active_tab_selects_a_neighbour() {
        let mut kernel = BrowserKernel::new(1, 200, 100);
        let first = kernel.open_tab("a", "A", PAGE_ONE);
        let second = kernel.open_tab("b", "B", PAGE_TWO);
        assert!(kernel.close_tab(second));
        assert_eq!(kernel.active_tab_id(), Some(first));
        assert!(kernel.close_tab(first));
        assert_eq!(kernel.active_tab_id(), None);
        assert_eq!(kernel.tab_count(), 0);
        assert!(!kernel.close_tab(99));
    }

    #[test]
    fn rendering_yields_opaque_bgra_at_the_viewport_size() {
        let mut kernel = BrowserKernel::new(1, 120, 80);
        let id = kernel.open_tab("a", "A", PAGE_ONE);
        let frame = kernel.render(id).unwrap().unwrap();
        assert_eq!(frame.width, 120);
        assert!(frame.height >= 80);
        assert_eq!(
            frame.bgra.len(),
            usize::from(frame.width) * usize::from(frame.height) * 4
        );
        assert!(frame.bgra.chunks_exact(4).all(|pixel| pixel[3] == 255));
    }

    #[test]
    fn presenting_encodes_the_active_tab() {
        let mut kernel = BrowserKernel::new(7, 80, 60);
        assert!(
            !kernel
                .present_active(&mut RecordingSink { frames: Vec::new() })
                .unwrap()
        );
        kernel.open_tab("a", "A", PAGE_ONE);
        let mut sink = RecordingSink { frames: Vec::new() };
        assert!(kernel.present_active(&mut sink).unwrap());
        assert_eq!(sink.frames.len(), 1);
        assert_eq!(sink.frames[0].0, 7);

        let fragments = kernel.encode_active().unwrap().unwrap();
        assert_eq!(fragments.first().unwrap()[..4], *b"VHR1");
        assert_eq!(fragments.last().unwrap()[..4], *b"VHE1");
    }

    #[test]
    fn viewport_changes_propagate_to_every_session() {
        let mut kernel = BrowserKernel::new(1, 100, 50);
        let id = kernel.open_tab("a", "A", PAGE_ONE);
        kernel.set_viewport(64, 48);
        assert_eq!(kernel.viewport(), (64, 48));
        let canvas = kernel.tab(id).unwrap().session().canvas();
        assert_eq!(canvas.width(), 64);
    }
}

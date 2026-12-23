use crate::action::Action;
use crate::key::{Key, KeyChord, KeySeq, Modifiers};
use crate::mode::{Mode, ModeMask};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BindingId(pub u64);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CallbackId(pub u64);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub id: BindingId,
    pub mode: Mode,
    pub seq: KeySeq,
    pub action: Action,
    pub desc: Option<String>,
    pub(crate) is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingInfo {
    pub mode: Mode,
    pub lhs: String,
    pub action: String,
    pub desc: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyMatch {
    Matched(Action),
    Pending,
    Consumed,
    Unmatched,
}

#[derive(Debug, Clone)]
pub struct Keymap {
    bindings: [Vec<Binding>; 6],
    pending: Vec<KeyChord>,
    next_id: u64,
}

impl Default for Keymap {
    fn default() -> Self {
        Self::new()
    }
}

impl Keymap {
    pub fn new() -> Self {
        Self {
            bindings: std::array::from_fn(|_| Vec::new()),
            pending: Vec::new(),
            next_id: 1,
        }
    }

    pub fn set(
        &mut self,
        modes: ModeMask,
        seq: KeySeq,
        action: Action,
        desc: Option<String>,
    ) -> Vec<BindingId> {
        self.set_with_origin(modes, seq, action, desc, false)
    }

    pub(crate) fn set_default(
        &mut self,
        modes: ModeMask,
        seq: KeySeq,
        action: Action,
        desc: Option<String>,
    ) -> Vec<BindingId> {
        self.set_with_origin(modes, seq, action, desc, true)
    }

    fn set_with_origin(
        &mut self,
        modes: ModeMask,
        seq: KeySeq,
        action: Action,
        desc: Option<String>,
        is_default: bool,
    ) -> Vec<BindingId> {
        if seq.is_empty() {
            return Vec::new();
        }
        let mut ids = Vec::new();
        for mode in modes.iter() {
            let bucket = &mut self.bindings[mode.index()];
            bucket.retain(|b| b.seq != seq);
            let id = BindingId(self.next_id);
            self.next_id += 1;
            bucket.push(Binding {
                id,
                mode,
                seq: seq.clone(),
                action: action.clone(),
                desc: desc.clone(),
                is_default,
            });
            ids.push(id);
        }
        ids
    }

    pub fn del(&mut self, modes: ModeMask, seq: &KeySeq) -> usize {
        let mut removed = 0;
        for mode in modes.iter() {
            let bucket = &mut self.bindings[mode.index()];
            let before = bucket.len();
            bucket.retain(|b| &b.seq != seq);
            removed += before - bucket.len();
        }
        removed
    }

    pub(crate) fn del_default(&mut self, modes: ModeMask, seq: &KeySeq) -> usize {
        let mut removed = 0;
        for mode in modes.iter() {
            let bucket = &mut self.bindings[mode.index()];
            let before = bucket.len();
            bucket.retain(|b| !(b.is_default && &b.seq == seq));
            removed += before - bucket.len();
        }
        removed
    }

    pub fn clear(&mut self, modes: ModeMask) {
        for mode in modes.iter() {
            self.bindings[mode.index()].clear();
        }
        self.pending.clear();
    }

    pub(crate) fn clear_defaults(&mut self) {
        for bucket in &mut self.bindings {
            bucket.retain(|b| !b.is_default);
        }
        self.pending.clear();
    }

    pub fn list(&self, mode: Mode) -> Vec<BindingInfo> {
        self.bindings[mode.index()]
            .iter()
            .map(|b| BindingInfo {
                mode: b.mode,
                lhs: b.seq.to_string(),
                action: b.action.label(),
                desc: b.desc.clone(),
            })
            .collect()
    }

    pub fn list_all(&self) -> Vec<BindingInfo> {
        let mut out = Vec::new();
        for mode in Mode::ALL {
            out.extend(self.list(mode));
        }
        out
    }

    pub fn list_matching_prefix(&self, mode: Mode, prefix: &[KeyChord]) -> Vec<BindingInfo> {
        if prefix.is_empty() {
            return self.list(mode);
        }
        self.bindings[mode.index()]
            .iter()
            .filter(|b| {
                let chords = b.seq.chords();
                chords.len() > prefix.len() && &chords[..prefix.len()] == prefix
            })
            .map(|b| {
                let rest = KeySeq(b.seq.chords()[prefix.len()..].to_vec());
                BindingInfo {
                    mode: b.mode,
                    lhs: rest.to_string(),
                    action: b.action.label(),
                    desc: b.desc.clone(),
                }
            })
            .collect()
    }

    pub fn reset_pending(&mut self) {
        self.pending.clear();
    }

    pub fn pending(&self) -> &[KeyChord] {
        &self.pending
    }

    pub fn resolve(&mut self, mode: Mode, chord: KeyChord) -> KeyMatch {
        if !self.pending.is_empty() && chord == KeyChord::new(Modifiers::none(), Key::Escape) {
            self.pending.clear();
            return KeyMatch::Consumed;
        }

        self.pending.push(chord.clone());
        let bucket = &self.bindings[mode.index()];
        let mut exact: Option<Action> = None;
        let mut has_longer_prefix = false;

        for binding in bucket {
            let chords = binding.seq.chords();
            if chords.len() < self.pending.len() {
                continue;
            }
            if &chords[..self.pending.len()] == self.pending.as_slice() {
                if chords.len() == self.pending.len() {
                    exact = Some(binding.action.clone());
                } else {
                    has_longer_prefix = true;
                }
            }
        }

        if has_longer_prefix {
            return KeyMatch::Pending;
        }
        if let Some(action) = exact {
            self.pending.clear();
            return KeyMatch::Matched(action);
        }

        let had_prefix = self.pending.len() > 1;
        self.pending.clear();
        if had_prefix {
            self.resolve(mode, chord)
        } else {
            KeyMatch::Unmatched
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::key::parse_key_seq;

    #[test]
    fn resolves_exact_prefix_pending_cancel_and_fallback() {
        let mut km = Keymap::new();
        km.set(
            ModeMask::NORMAL,
            parse_key_seq("gg", " ").unwrap(),
            Action::ScrollTop,
            None,
        );
        km.set(
            ModeMask::NORMAL,
            parse_key_seq("G", " ").unwrap(),
            Action::ScrollBottom,
            None,
        );

        let g_prefix = parse_key_seq("g", " ").unwrap().0;
        let matches = km.list_matching_prefix(Mode::Normal, &g_prefix);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].lhs, "g");
        assert_eq!(matches[0].action, "scroll_top");
        km.set(
            ModeMask::NORMAL,
            parse_key_seq("j", " ").unwrap(),
            Action::ScrollLine(1),
            None,
        );
        km.set(
            ModeMask::NORMAL,
            parse_key_seq("<Esc>", " ").unwrap(),
            Action::Stop,
            None,
        );

        let g = parse_key_seq("g", " ").unwrap().0.pop().unwrap();
        let j = parse_key_seq("j", " ").unwrap().0.pop().unwrap();
        let esc = parse_key_seq("<Esc>", " ").unwrap().0.pop().unwrap();
        let x = parse_key_seq("x", " ").unwrap().0.pop().unwrap();

        assert_eq!(km.resolve(Mode::Normal, g.clone()), KeyMatch::Pending);
        assert_eq!(km.resolve(Mode::Normal, g.clone()), KeyMatch::Matched(Action::ScrollTop));

        // Escape cancels pending prefix without emitting Stop.
        assert_eq!(km.resolve(Mode::Normal, g.clone()), KeyMatch::Pending);
        assert_eq!(km.resolve(Mode::Normal, esc), KeyMatch::Consumed);
        assert!(km.pending().is_empty());

        // Mistyped prefix clears pending and re-evaluates the second chord fresh.
        assert_eq!(km.resolve(Mode::Normal, g.clone()), KeyMatch::Pending);
        assert_eq!(km.resolve(Mode::Normal, j), KeyMatch::Matched(Action::ScrollLine(1)));

        // Mistyped prefix with unmatched second key returns Unmatched and leaves pending empty.
        assert_eq!(km.resolve(Mode::Normal, g), KeyMatch::Pending);
        assert_eq!(km.resolve(Mode::Normal, x), KeyMatch::Unmatched);
        assert!(km.pending().is_empty());
    }

    #[test]
    fn waits_when_longer_binding_shares_exact_prefix() {
        let mut km = Keymap::new();
        km.set(
            ModeMask::NORMAL,
            parse_key_seq("g", " ").unwrap(),
            Action::Reload,
            None,
        );
        km.set(
            ModeMask::NORMAL,
            parse_key_seq("gg", " ").unwrap(),
            Action::ScrollTop,
            None,
        );

        let g = parse_key_seq("g", " ").unwrap().0.pop().unwrap();
        assert_eq!(km.resolve(Mode::Normal, g.clone()), KeyMatch::Pending);
        assert_eq!(km.resolve(Mode::Normal, g), KeyMatch::Matched(Action::ScrollTop));
    }

    #[test]
    fn supports_set_replace_del_and_clear() {
        let mut km = Keymap::new();
        let seq = parse_key_seq("<C-k>", " ").unwrap();
        km.set(ModeMask::NORMAL_INSERT, seq.clone(), Action::FocusSearch, None);
        km.set(ModeMask::NORMAL, seq.clone(), Action::FocusAddressBar, Some("addr".into()));

        assert_eq!(km.list(Mode::Normal).len(), 1);
        assert_eq!(km.list(Mode::Normal)[0].action, "focus_address_bar");
        assert_eq!(km.list(Mode::Insert)[0].action, "focus_search");

        assert_eq!(km.del(ModeMask::NORMAL_INSERT, &seq), 2);
        assert!(km.list(Mode::Normal).is_empty());
        assert!(km.list(Mode::Insert).is_empty());

        km.set(ModeMask::NORMAL, parse_key_seq("o", " ").unwrap(), Action::OpenPrompt(String::new()), None);
        km.clear(ModeMask::NORMAL);
        assert!(km.list(Mode::Normal).is_empty());
    }
}

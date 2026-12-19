//! Jouer au clavier MIDI, harmonie en direct.

use super::*;

/// Un son tel qu'il s'écrit dans un motif (`oh`, `brk`, `brk:2`, ou son numéro sur une piste `sample`).
fn sound_name(v: &lang::Value, kind: crate::steps::Kind, bank: &crate::samples::SampleBank) -> Option<String> {
    match v {
        lang::Value::Slice { slice, .. } => Some(slice.to_string()),
        lang::Value::Sample(id) if kind == crate::steps::Kind::Slices => bank.names.values().find_map(|ids| ids.iter().position(|i| i == id)).map(|i| i.to_string()),
        lang::Value::Drum(d) => crate::voice::Drum::NAMES.split(' ').find(|n| crate::voice::Drum::from_name(n) == Some(*d)).map(str::to_string),
        lang::Value::Sample(id) => bank.names.iter().find_map(|(n, ids)| ids.iter().position(|i| i == id).map(|i| if i == 0 { n.clone() } else { format!("{n}:{i}") })),
        _ => None,
    }
}

impl Control {
    // ─── Clavier MIDI ───────────────────────────────────────────────────────

    /// `clavier a lead [saw]` : le clavier joue la piste `lead` du set de A (créée si elle
    /// n'existe pas, avec ce synthé) ; ouvre l'entrée MIDI s'il n'y en a qu'une.
    pub fn keys_arm(&mut self, d: usize, track: &str, synth: Option<&str>) {
        self.keys_arm_with(d, track, synth, "att 0.005 dec 0.2 sus 0.6 rel 0.25 gain 0.45");
    }

    /// Arme le clavier sur une piste, créée au besoin avec ce synthé et ces réglages.
    pub fn keys_arm_with(&mut self, d: usize, track: &str, synth: Option<&str>, params: &str) {
        let dl = deck_letter(d);
        let Some(path) = self.decks[d].as_ref().map(|f| f.path.clone()) else {
            say(format!("  clavier : pas de set .dj sur {dl} (`load {} monset.dj`, ou `platine new monset.dj`)", dl.to_ascii_lowercase()));
            return;
        };
        let track = crate::remix::sample_name(track, &|_| false);
        let src = std::fs::read_to_string(&path).unwrap_or_default();
        if !crate::steps::rows(&src).iter().any(|r| r.name == track) {
            let w = synth.unwrap_or("pluck");
            if crate::voice::Wave::from_name(w).is_none() {
                say(format!("  clavier : « {w} » ? — sine tri saw square supersaw pluck fm"));
                return;
            }
            let sep = if src.is_empty() || src.ends_with('\n') { "" } else { "\n" };
            let new = format!("{src}{sep}\n// joué au clavier\n{track:<6} {w} \"~\"  {params}\n");
            if let Err(e) = self.save_set_src(d, &new) {
                say(format!("  ✗ clavier : {e}"));
                return;
            }
            say(format!("  + piste `{track}` ({w}) ajoutée au set de {dl}"));
        }
        let (harm, harm_key) = self.keys.as_ref().map_or((Default::default(), None), |k| (k.harm, k.harm_key));
        self.keys = Some(Keys { deck: d, track: track.clone(), slot: 0, drum: None, rec: None, down: Default::default(), harm, harm_key });
        if !self.keys_resolve() {
            self.keys = None;
            return;
        }
        let what = match self.keys.as_ref().and_then(|k| k.drum.as_ref()) {
            Some((_, s)) => format!("chaque touche joue « {s} »"),
            None => "les notes jouent".into(),
        };
        say(format!("  🎹 clavier → `{track}` du deck {dl} : {what} · `clavier rec 4` enregistre une boucle de 4 mesures · `clavier off`"));
        if self.keys_in.is_none() {
            self.keys_open(None);
        }
    }

    /// Retrouve la piste armée dans le set (son rang a pu changer) et ce que joue une touche.
    pub(crate) fn keys_resolve(&mut self) -> bool {
        let Some(k) = self.keys.as_ref() else { return false };
        let (d, name) = (k.deck, k.track.clone());
        let Some(f) = self.decks[d].as_ref() else { return false };
        let src = std::fs::read_to_string(&f.path).unwrap_or_default();
        let set = match lang::parse(&src, f.bank.clone()) {
            Ok(s) => s,
            Err(e) => {
                say(format!("  clavier : le set ne se lit pas ({})", e.msg));
                return false;
            }
        };
        let Some((ti, tr)) = set.tracks.iter().enumerate().find(|(_, t)| t.name == name) else {
            say(format!("  clavier : pas de piste `{name}` dans le set"));
            return false;
        };
        let drum = match tr.kind {
            lang::TrackKind::Synth(_) => None,
            lang::TrackKind::Drums => {
                let mut ev = Vec::new();
                tr.pattern.query(0, 0.0, 1.0, &mut ev);
                let row = crate::steps::rows(&src).into_iter().find(|r| r.name == name);
                // Le son écrit dans les prises : le plus fréquent d'un motif simple, le premier joué d'un
                // motif avancé, sinon d'après le nom de la piste.
                let kind = row.as_ref().map_or(crate::steps::Kind::Sounds, |r| r.kind);
                let sound = row
                    .and_then(|r| crate::steps::to_steps(&r.pattern).and_then(|s| crate::steps::main_sound(&s)))
                    .or_else(|| ev.first().and_then(|e| sound_name(&e.v, kind, &f.bank)))
                    .unwrap_or_else(|| crate::steps::fallback_sound(&name, kind, |s| f.bank.names.contains_key(s)));
                let v = ev.first().map(|e| e.v).or_else(|| crate::voice::Drum::from_name(&sound).map(lang::Value::Drum)).unwrap_or(lang::Value::Drum(crate::voice::Drum::Bd));
                Some((v, sound))
            }
        };
        if let Some(k) = self.keys.as_mut() {
            k.slot = d * lang::MAX_TRACKS + ti;
            k.drum = drum;
        }
        true
    }

    /// Ouvre l'entrée MIDI du clavier : par numéro ou morceau de nom, ou la seule branchée.
    pub fn keys_open(&mut self, spec: Option<&str>) {
        let names: Vec<String> = match midir::MidiInput::new("platine") {
            Ok(mi) => mi.ports().iter().map(|p| mi.port_name(p).unwrap_or_default()).collect(),
            Err(e) => {
                say(format!("  clavier : MIDI indisponible ({e})"));
                return;
            }
        };
        let spec = match spec {
            Some(s) => s.to_string(),
            None if names.len() == 1 => "0".into(),
            None if names.is_empty() => {
                say("  clavier : aucune entrée MIDI branchée — le clavier virtuel ⌨ VIRTUEL (souris, clavier de l'ordinateur) et les touches libres d'un contrôleur ouvert avec --midi-ctl jouent aussi");
                return;
            }
            None => {
                let list: Vec<String> = names.iter().enumerate().map(|(i, n)| format!("{i}: {n}")).collect();
                say(format!("  clavier : plusieurs entrées MIDI — `clavier port N` : {}", list.join(" · ")));
                return;
            }
        };
        let (Some(me), Some(shared)) = (Some(self.me.clone()), self.shared_arc.clone()) else { return };
        let handler: crate::midi::Handler = Box::new(move |msg: &[u8]| {
            if let Some(c) = me.upgrade()
                && let Ok(mut c) = c.lock()
            {
                c.on_key_msg(msg, &shared);
            }
        });
        self.keys_in = None;
        match crate::midi::open_input(&spec, crate::midi::InputUse { clock: None, other: Some(handler) }, say) {
            Ok((conn, name)) => {
                say(format!("  🎹 entrée MIDI du clavier : {name}"));
                self.keys_in = Some((conn, name));
            }
            Err(e) => say(format!("  clavier : {e}")),
        }
    }

    pub(crate) fn on_key_msg(&mut self, msg: &[u8], shared: &Shared) {
        if let Some((k, vel, on)) = crate::clavier::note_msg(msg) {
            self.key_note(k, vel, on, shared);
        }
    }

    /// Une touche du clavier : la note s'entend tout de suite ; en enregistrement, elle s'écrit
    /// au pas le plus proche de la boucle, et sa longueur quand elle est relâchée.
    pub fn key_note(&mut self, key: u8, vel: f32, on: bool, shared: &Shared) {
        let Some(k) = self.keys.as_ref() else { return };
        let outs = if !on || k.drum.is_some() || k.harm == crate::clavier::Harm::Libre {
            vec![key]
        } else {
            crate::clavier::harmonize(key, k.harm, k.harm_key.or_else(|| self.harmony_key(shared)))
        };
        self.key_play(key, outs, vel, on, shared);
    }

    /// La tonalité sur laquelle le clavier joue juste : celle du morceau qui s'entend (transposé
    /// comme il sonne), sinon d'un morceau chargé.
    pub fn harmony_key(&self, shared: &Shared) -> Option<crate::key::Key> {
        let heard = self.mix_target(shared).map(|(d, _)| d);
        heard.into_iter().chain(0..DECKS).find_map(|d| self.deck_key(d))
    }


    /// `clavier gamme [Am]`, `clavier accords`, `clavier libre` : ce que joue une touche, et sur
    /// quelle tonalité (sinon celle du morceau qui s'entend, suivie en direct).
    pub fn keys_harm(&mut self, mode: crate::clavier::Harm, key: Option<&str>, shared: &Shared) {
        let fixed = match key {
            Some(s) => match crate::key::Key::parse(s) {
                Some(k) => Some(k),
                None => {
                    say(format!("  clavier : tonalité « {s} » ? — Am, F#m, Bb, ou en Camelot (8A)"));
                    return;
                }
            },
            None => None,
        };
        let Some(k) = self.keys.as_mut() else {
            say("  clavier : choisis d'abord la piste (`clavier a lead`)");
            return;
        };
        k.harm = mode;
        k.harm_key = fixed;
        let on = match fixed.or_else(|| self.harmony_key(shared)) {
            Some(t) if fixed.is_some() => format!("en {} ({})", t.name(), t.camelot()),
            Some(t) => format!("sur le morceau qui s'entend, en ce moment {} ({})", t.name(), t.camelot()),
            None => "dès qu'un morceau à la tonalité connue s'entendra".into(),
        };
        say(match mode {
            crate::clavier::Harm::Libre => "  🎹 clavier libre : chaque touche joue sa note".to_string(),
            crate::clavier::Harm::Gamme => format!("  🎹 clavier dans la gamme, {on} : une touche hors gamme joue la note voisine"),
            crate::clavier::Harm::Accords => format!("  🎹 clavier en accords, {on} : chaque touche joue l'accord de son degré (trois sons, toujours justes)"),
        });
    }

    /// Les accords des pads pour le deck `d` : sa tonalité entendue (sinon celle du clavier).
    pub fn pad_chords(&self, d: usize, shared: &Shared) -> Option<(crate::key::Key, Vec<crate::clavier::PadChord>)> {
        let k = self.deck_key(d).or_else(|| self.keys.as_ref().and_then(|k| k.harm_key)).or_else(|| self.harmony_key(shared))?;
        Some((k, crate::clavier::pad_chords(&k)))
    }

    /// `accords a` : les accords qui sonnent juste sur le morceau de A.
    pub fn chords_show(&self, d: usize, shared: &Shared) {
        match self.pad_chords(d, shared) {
            Some((k, list)) => {
                let l: Vec<String> = list.iter().map(|(r, n, _)| format!("{r} {n}")).collect();
                say(format!("  {} en {} ({}) : {}", deck_letter(d), k.name(), k.camelot(), l.join(" · ")));
                say("  pads ACCORDS sous le deck pour les jouer · `clavier accords` : chaque touche du clavier joue celui de son degré");
            }
            None => say(format!("  {} : tonalité inconnue", deck_letter(d))),
        }
    }

    /// Pad d'accord `i` (0 … 7) du deck `d`, enfoncé ou relâché : l'accord sur la piste du clavier
    /// (créée au besoin, `accords` en supersaw, dans le premier set .dj chargé).
    pub fn keys_chord(&mut self, d: usize, i: usize, on: bool, shared: &Shared) {
        if on && self.keys.is_none() {
            let Some(set) = (0..DECKS).find(|&k| self.decks[k].is_some()) else {
                say("  accords : il faut un set .dj chargé (les accords jouent sur une de ses pistes) — `platine new monset.dj`, puis `load c monset.dj`");
                return;
            };
            self.keys_arm_with(set, "accords", Some("supersaw"), "att 0.02 dec 0.3 sus 0.7 rel 0.5 lpf 3000 chorus 0.3 gain 0.16");
            if self.keys.is_none() {
                return;
            }
        }
        let id = 120 + i.min(7) as u8;
        let outs = match (on, self.pad_chords(d, shared)) {
            (true, Some((_, list))) => list.get(i).map(|c| c.2.iter().filter_map(|m| u8::try_from(*m).ok()).collect()).unwrap_or_default(),
            (true, None) => {
                say(format!("  accords : la tonalité de {} n'est pas connue", deck_letter(d)));
                return;
            }
            _ => Vec::new(),
        };
        self.key_play(id, outs, 0.8, on, shared);
    }
    /// Joue (ou relâche) les notes `outs` d'une touche `key` sur la piste armée, et les enregistre.
    /// Au relâchement, ce sont les notes que la touche a lancées qui s'arrêtent.
    pub(crate) fn key_play(&mut self, key: u8, outs: Vec<u8>, vel: f32, on: bool, shared: &Shared) {
        let Some(k) = self.keys.as_mut() else { return };
        let pos = shared.pos_now();
        if on {
            // Une touche rejouée sans avoir été relâchée : ses anciennes notes s'arrêtent d'abord.
            if let Some((_, old)) = k.down.remove(&key) {
                for (o, _) in old {
                    let _ = self.tx.send(Cmd::Live { slot: k.slot, key: o, value: None, vel: 0.0 });
                }
            }
            let mut played = Vec::new();
            for o in outs {
                let value = match &k.drum {
                    Some((v, _)) => *v,
                    None => lang::Value::Note(o as f32),
                };
                let _ = self.tx.send(Cmd::Live { slot: k.slot, key: o, value: Some(value), vel: vel.max(0.05) });
                let step = k.rec.as_mut().filter(|r| pos >= r.start - 1.0 / 32.0).map(|r| {
                    let s = r.take.push(crate::clavier::step_at(pos, r.start, r.take.bars), o as i32);
                    r.dirty = true;
                    s
                });
                played.push((o, step));
            }
            k.down.insert(key, (pos, played));
        } else if let Some((p0, played)) = k.down.remove(&key) {
            for (o, step) in played {
                let _ = self.tx.send(Cmd::Live { slot: k.slot, key: o, value: None, vel: 0.0 });
                if let (Some(s), Some(r)) = (step, k.rec.as_mut()) {
                    r.take.set_len(s, o as i32, crate::clavier::len_between(p0, pos));
                    r.dirty = true;
                }
            }
        }
    }

    /// `clavier rec 4` : enregistre une boucle de 4 mesures à partir de la prochaine mesure.
    pub fn keys_rec(&mut self, bars: u32, shared: &Shared) {
        let Some(k) = self.keys.as_ref() else {
            say("  clavier : choisis d'abord la piste (`clavier a lead`)");
            return;
        };
        if !shared.running.load(Ordering::Relaxed) {
            say("  clavier : lance la lecture (l'enregistrement suit les mesures du maître)");
            return;
        }
        let before = self.decks[k.deck]
            .as_ref()
            .and_then(|f| std::fs::read_to_string(&f.path).ok())
            .and_then(|src| crate::steps::rows(&src).into_iter().find(|r| r.name == k.track).map(|r| r.pattern))
            .unwrap_or_else(|| "~".into());
        let start = shared.pos_now().floor() + 1.0;
        let take = crate::clavier::Take::new(bars);
        say(format!(
            "  ● clavier : boucle de {} mesure(s) sur `{}`, à partir de la mesure {} — chaque tour s'écrit dans le set et rejoue ; `clavier rec off` pour finir",
            take.bars,
            k.track,
            start as i64 + 1
        ));
        if let Some(k) = self.keys.as_mut() {
            k.rec = Some(KeyRec { take, start, before, dirty: false, written: -1 });
        }
    }

    /// Fin de l'enregistrement : la dernière prise est écrite.
    pub fn keys_rec_off(&mut self) {
        if self.keys.as_ref().is_some_and(|k| k.rec.is_some()) {
            self.keys_write();
            if let Some(r) = self.keys.as_mut().and_then(|k| k.rec.take()) {
                say(format!("  ■ clavier : {} note(s) gardée(s) dans le set — `back` pour revenir en arrière", r.take.notes()));
            }
        } else {
            say("  clavier : pas d'enregistrement en cours");
        }
    }

    /// `clavier efface` : la prise est oubliée, la piste reprend son motif d'avant.
    pub fn keys_clear(&mut self) {
        let Some((d, track, before)) = self.keys.as_mut().and_then(|k| k.rec.as_mut().map(|r| (k.deck, k.track.clone(), r.before.clone()))) else {
            say("  clavier : pas d'enregistrement en cours");
            return;
        };
        if let Some(r) = self.keys.as_mut().and_then(|k| k.rec.as_mut()) {
            r.take.hits.clear();
            r.dirty = false;
        }
        if self.write_track(d, &track, &before) {
            say(format!("  clavier : prise effacée, `{track}` reprend « {before} »"));
        }
    }

    pub fn keys_off(&mut self) {
        if self.keys.as_ref().is_some_and(|k| k.rec.is_some()) {
            self.keys_rec_off();
        }
        if let Some(k) = self.keys.take() {
            for key in k.down.keys() {
                let _ = self.tx.send(Cmd::Live { slot: k.slot, key: *key, value: None, vel: 0.0 });
            }
        }
        self.keys_in = None;
        say("  clavier : off");
    }

    /// Juste avant la fin de chaque tour (un cinquième de mesure), la prise est écrite : le set
    /// relu tombe sur le début du tour suivant, qui la rejoue.
    pub(crate) fn keys_tick(&mut self, shared: &Shared) {
        let Some(r) = self.keys.as_ref().and_then(|k| k.rec.as_ref()) else { return };
        let rel = shared.pos_now() - r.start;
        if rel < 0.0 {
            return;
        }
        let bars = r.take.bars as f64;
        let pass = (rel / bars).floor() as i64;
        if r.dirty && rel - pass as f64 * bars >= bars - 0.2 && r.written != pass {
            if let Some(r) = self.keys.as_mut().and_then(|k| k.rec.as_mut()) {
                r.written = pass;
            }
            self.keys_write();
        }
    }

    /// Écrit la prise dans la piste armée.
    pub(crate) fn keys_write(&mut self) {
        let Some(k) = self.keys.as_mut() else { return };
        let Some(r) = k.rec.as_mut() else { return };
        r.dirty = false;
        if r.take.hits.is_empty() {
            return;
        }
        let pattern = r.take.pattern(k.drum.as_ref().map(|(_, s)| s.as_str()));
        let (d, track) = (k.deck, k.track.clone());
        self.write_track(d, &track, &pattern);
    }

    /// Remplace le motif de la piste `track` du set de `d`.
    pub(crate) fn write_track(&mut self, d: usize, track: &str, pattern: &str) -> bool {
        let Some(path) = self.decks[d].as_ref().map(|f| f.path.clone()) else { return false };
        let src = std::fs::read_to_string(&path).unwrap_or_default();
        let Some(row) = crate::steps::rows(&src).into_iter().find(|r| r.name == track) else {
            say(format!("  clavier : la piste `{track}` a disparu du set"));
            return false;
        };
        if row.pattern == pattern {
            return true;
        }
        match self.save_set_src(d, &crate::steps::replace(&src, &row, pattern)) {
            Ok(()) => true,
            Err(e) => {
                say(format!("  ✗ clavier : {e}"));
                false
            }
        }
    }

    /// `clavier` : où joue le clavier, son entrée, l'enregistrement, et les entrées MIDI.
    pub fn keys_show(&self) {
        match &self.keys {
            Some(k) => {
                let rec = k.rec.as_ref().map(|r| format!(" · ● boucle de {} mesure(s), {} note(s)", r.take.bars, r.take.notes())).unwrap_or_default();
                let harm = match (k.harm, k.harm_key) {
                    (crate::clavier::Harm::Libre, _) => String::new(),
                    (h, Some(t)) => format!(" · {} en {}", h.label(), t.name()),
                    (h, None) => format!(" · {} sur le morceau", h.label()),
                };
                say(format!("  🎹 clavier → `{}` du deck {}{harm}{rec}", k.track, deck_letter(k.deck)));
            }
            None => say("  clavier : off — `clavier a lead [saw]` le fait jouer la piste `lead` du set de A (créée au besoin)"),
        }
        match &self.keys_in {
            Some((_, n)) => say(format!("  entrée : {n}")),
            None => {
                let names: Vec<String> = midir::MidiInput::new("platine").map(|mi| mi.ports().iter().map(|p| mi.port_name(p).unwrap_or_default()).collect()).unwrap_or_default();
                if names.is_empty() {
                    say("  entrées MIDI : aucune");
                } else {
                    say(format!("  entrées MIDI (`clavier port N`) : {}", names.iter().enumerate().map(|(i, n)| format!("{i}: {n}")).collect::<Vec<_>>().join(" · ")));
                }
            }
        }
    }
}

//! Pilote automatique et plan de soirée.

use super::*;

impl Control {
    // ─── Pilote automatique ─────────────────────────────────────────────────

    pub fn pilot_set(&mut self, on: bool, shared: &Shared) {
        match (on, self.pilot.is_some()) {
            (true, false) => {
                let style = crate::pilot::Style::Equilibre;
                self.automix = None;
                self.autogain = true;
                let mut p = Pilot::new(style, self.tx.clone());
                p.note(format!(
                    "aux commandes ({}) : je choisis, charge et enchaîne les morceaux{} — `pilote off` pour reprendre la main",
                    style.label(),
                    if self.plan.is_some() { ", en suivant le plan de soirée" } else if !self.queue.is_empty() { ", en commençant par la file" } else { "" }
                ));
                self.pilot = Some(p);
                self.pilot_tick(shared, 0.0);
            }
            (false, true) => {
                self.pilot = None;
                self.tx.note("// pilote : coupé, tu as la main".into());
                say("  pilote coupé : tu as la main (la transition en cours continue)");
            }
            _ => {}
        }
    }

    /// Le morceau à passer ensuite : la file d'abord, sinon le meilleur de la bibliothèque
    /// (tempo, tonalité, énergie voulue, variété, étoiles, demandes du public).
    pub(crate) fn pilot_choose(&self, p: &Pilot, shared: &Shared) -> Option<(PathBuf, String, Option<u32>)> {
        let loaded = |path: &Path| self.media.iter().flatten().any(|m| m.path == path);
        let skip = |path: &Path| self.tracklist.contains(path) || loaded(path) || p.skip.iter().any(|s| s == path) || p.played.iter().any(|s| s == path);
        if let Some(q) = self.queue.iter().find(|q| q.is_file() && !skip(q)) {
            let why = if self.plan.is_some() { "suivant du plan de soirée" } else { "suivant de ta file d'attente" };
            return Some((q.clone(), why.into(), None));
        }
        let votes: HashMap<PathBuf, (u32, u32)> = self
            .crowd
            .as_ref()
            .and_then(|srv| srv.board.lock().ok().map(|b| b.reqs.iter().filter(|r| !r.played).filter_map(|r| Some((r.found.clone()?, (r.id, r.votes)))).collect()))
            .unwrap_or_default();
        // Les morceaux pas encore analysés restent possibles (moins bien notés) : ils le sont au chargement.
        let rules = &self.pilot_rules;
        let pool: Vec<&crate::library::Entry> = self.library.iter().filter(|e| !skip(&e.path) && rules.allows(e).is_ok()).collect();
        if pool.is_empty() {
            return None;
        }
        let bpms: Vec<f64> = pool.iter().filter_map(|e| e.bpm()).collect();
        let range = if bpms.is_empty() { (120.0, 130.0) } else { (bpms.iter().copied().fold(f64::MAX, f64::min), bpms.iter().copied().fold(0.0, f64::max)) };
        let cur = self.mix_target(shared);
        let cur_energy = cur
            .and_then(|(d, _)| {
                let path = &self.media[d].as_ref()?.path;
                self.library.iter().find(|e| e.path == *path).map(|e| crate::plan::energy_of(e, range))
            })
            .unwrap_or(2.5);
        let want = match self.plan_status(shared) {
            Some(st) if self.plan.as_ref().is_some_and(|pl| pl.started.is_some()) => st.want,
            _ if cur.is_none() => 2.0,
            _ => p.style.next_energy(cur_energy),
        };
        let mut recent = crate::pilot::Recent::default();
        for pl in self.tracklist.played.iter().rev().take(6).rev() {
            recent.artists.extend(crate::pilot::artist_of(&pl.name));
            if let Some(e) = self.library.iter().find(|e| e.path == pl.path) {
                recent.folders.push(e.folder.clone());
            }
        }
        let cands: Vec<crate::pilot::Cand> = pool
            .iter()
            .map(|e| crate::pilot::Cand { entry: e, energy: crate::plan::energy_of(e, range), votes: votes.get(&e.path).map(|v| v.1), bonus: rules.bonus(e) })
            .collect();
        let (i, why) = crate::pilot::pick(&cands, cur.as_ref().map(|c| &c.1), want, &recent)?;
        let e = cands[i].entry;
        let detail = match e.bpm() {
            Some(b) => format!("{why} · {b:.1} bpm{}", e.key().map(|k| format!(" · {k}")).unwrap_or_default()),
            None => "pas encore analysé : je le découvre au chargement".into(),
        };
        Some((e.path.clone(), detail, votes.get(&e.path).map(|v| v.0)))
    }

    pub(crate) fn pilot_tick(&mut self, shared: &Shared, dt: f32) {
        let Some(mut p) = self.pilot.take() else { return };
        self.pilot_step(&mut p, shared, dt);
        self.pilot = Some(p);
    }

    pub(crate) fn pilot_step(&mut self, p: &mut Pilot, shared: &Shared, dt: f32) {
        // Transition finie : le tempo rejoint en douceur celui du morceau qui joue (0,3 % par mesure).
        if self.mixing.is_none()
            && let Some(b) = p.glide.take()
            && !self.pilot_rules.tempo
        {
            let cur = shared.bpm() as f64;
            let gap = crate::pilot::tempo_gap(cur, b);
            if gap > 0.002 {
                let bars = (gap / 0.003).ceil().clamp(4.0, 64.0) as f32;
                let _ = self.tx.send(Cmd::Bpm { bpm: b as f32, bars });
                p.note(format!("le tempo glisse de {cur:.1} à {b:.1} bpm sur {bars} mesures"));
            }
        }
        if self.mixing.is_some() {
            p.quiet = 0.0;
            return;
        }
        let Some((cd, _)) = self.mix_target(shared) else {
            self.pilot_restart(p, shared);
            return;
        };
        let v = shared.deck(cd);
        if shared.level_db() < -55.0 && v.playing {
            p.quiet += dt;
        } else {
            p.quiet = 0.0;
        }
        // Le deck du suivant : de l'autre côté (B ou D en face de A ou C), sans set .dj ni entrée audio.
        let free = |d: usize| d != cd && self.decks[d].is_none() && self.input_deck != Some(d) && !self.pilot_rules.decks[d];
        let others = if cd % 2 == 0 { [1, 3, 2, 0] } else { [0, 2, 3, 1] };
        let Some(nd) = p.next.as_ref().map(|n| n.deck).filter(|d| free(*d)).or_else(|| others.into_iter().find(|&d| free(d))) else { return };
        let master = shared.pos_now() * 4.0;
        // Le morceau qui sort va finir avant que le suivant soit prêt : ses 4 dernières mesures bouclent.
        if let Some(outm) = self.media[cd].as_ref() {
            let beat = outm.meta.beat_at(v.secs);
            let left = outm.meta.beat_at(outm.secs) - beat;
            let ready = p.next.as_ref().is_some_and(|n| n.plan.is_some());
            if !ready && !v.looping && (17.0..40.0).contains(&left) && beat.rem_euclid(4.0) < 0.3 {
                self.deck_cmd(cd, DeckOp::Loop(16.0));
                p.holding = true;
                p.note(format!("« {} » finit avant que le suivant soit prêt : ses 4 dernières mesures bouclent", outm.name));
            }
        }
        // Le suivant : celui que le DJ a posé, sinon le choix du pilote.
        let still = p.next.as_ref().is_some_and(|n| n.deck == nd && self.media[nd].as_ref().is_some_and(|m| m.path == n.path));
        if !still {
            p.next = None;
            match &self.media[nd] {
                Some(m) if m.loading => return,
                _ if shared.deck(nd).playing => return,
                Some(m) if !self.tracklist.contains(&m.path) && !p.played.contains(&m.path) => {
                    let (path, name) = (m.path.clone(), m.name.clone());
                    p.note(format!("je garde « {name} », posé sur le deck {} : il passe ensuite", deck_letter(nd)));
                    p.next = Some(NextUp { deck: nd, path, name, why: "posé par toi".into(), request: None, plan: None, start: None });
                }
                _ => {
                    match self.pilot_choose(p, shared) {
                        Some((path, why, request)) => match self.load_checked(nd, &path, shared, false) {
                            Ok(()) => {
                                let name = title_of(&path);
                                p.note(format!("ensuite « {name} » sur {} — {why}", deck_letter(nd)));
                                p.starved = false;
                                p.next = Some(NextUp { deck: nd, path, name, why, request, plan: None, start: None });
                            }
                            Err(e) => {
                                p.note(format!("✗ « {} » : {e} — j'en prends un autre", title_of(&path)));
                                p.skip.push(path);
                            }
                        },
                        None if !p.starved => {
                            p.starved = true;
                            p.note("plus rien à proposer (tout est passé) : je laisse finir");
                        }
                        None => {}
                    }
                    return;
                }
            }
        }
        // Le suivant est chargé : la transition se décide une fois, avec la structure des deux morceaux.
        if p.next.as_ref().is_some_and(|n| n.plan.is_none()) {
            let (Some(outm), Some(inm)) = (self.media[cd].as_ref(), self.media[nd].as_ref().filter(|m| !m.loading)) else { return };
            let energy = |path: &Path| self.library.iter().find(|e| e.path == path).and_then(|e| e.energy()).unwrap_or(3.0);
            let out_side = crate::pilot::Side { bpm: outm.meta.bpm, key: self.deck_key(cd), energy: energy(&outm.path), beats: outm.meta.beat_at(outm.secs), parts: outm.parts.as_deref() };
            let in_side = crate::pilot::Side { bpm: inm.meta.bpm, key: inm.meta.tonality(), energy: energy(&inm.path), beats: inm.meta.beat_at(inm.secs), parts: inm.parts.as_deref() };
            let beat = outm.meta.beat_at(v.secs);
            let mut t = crate::pilot::plan(&out_side, &in_side, p.style, beat / 4.0);
            t.kind = crate::pilot::vary(t.kind, p.style, p.mixes, &out_side, &in_side);
            // Rien n'impose de transition particulière : on la choisit comme tu les fais.
            let room = (out_side.beats / 4.0 - t.out_bar as f64).max(1.0) as f32;
            if t.kind == "fondu"
                && !t.tempo_jump
                && let Some((k, b, pct)) = self.style_pick(shared, cd, nd)
            {
                t.kind = k;
                t.bars = b.min(room).max(1.0);
                t.why = format!("{} ; ton style : {k} ({pct} % de tes transitions)", t.why);
            }
            if matches!(t.kind, "fondu" | "basses") && p.mixes % 2 == 1 && shared.deck(cd).stems.is_some() && shared.deck(nd).stems.is_some() {
                t.kind = "stems";
            }
            // Tes règles passent en dernier : une transition interdite est remplacée.
            let rules = &self.pilot_rules;
            if !rules.transition_ok(t.kind)
                && let Some(k) = rules.transition(t.kind)
            {
                t.why = format!("{} ; règle : {} interdite → {k}", t.why, t.kind);
                t.kind = k;
                t.bars = t.bars.max(if matches!(k, "fondu" | "basses" | "filtre") { 4.0 } else { 1.0 }).min(room);
            }
            if rules.key && t.semis != 0 {
                t.why = format!("{} ; ton verrouillé : pas de transposition", t.why);
                t.semis = 0;
            }
            let mut start = ((master + (t.out_bar as f64 * 4.0 - beat)) / 4.0).round() * 4.0;
            if v.looping {
                start = ((master + 1.5) / 4.0).ceil() * 4.0;
            }
            let entry = inm.meta.secs_at(t.in_bar as f64 * 4.0).max(0.0);
            let (out_name, in_name) = (outm.name.clone(), inm.name.clone());
            if t.semis != 0 {
                self.transpose(nd, t.semis);
            }
            self.keylock[nd] = true;
            self.deck_cmd(nd, DeckOp::Keylock(true));
            self.deck_cmd(nd, DeckOp::Cue { secs: entry, play: false });
            let wait = (start - master) * 60.0 / (shared.bpm().max(1.0) as f64);
            p.note(format!(
                "« {out_name} » → « {in_name} » : {} sur {} mesure{}, mesure {} (dans {}) — {}",
                t.kind,
                t.bars,
                if t.bars > 1.0 { "s" } else { "" },
                t.out_bar + 1,
                clock(wait),
                t.why
            ));
            if let Some(n) = p.next.as_mut() {
                n.plan = Some(t);
                n.start = Some(start);
            }
        }
        let Some(n) = p.next.as_mut() else { return };
        let (Some(t), Some(mut start)) = (n.plan.clone(), n.start) else { return };
        // Filet de sécurité : un blanc de plus de 4 s, on enchaîne tout de suite.
        if p.quiet > 4.0 && !self.audible(cd, shared) {
            p.quiet = 0.0;
            self.pilot_audible(cd, shared);
            p.note(format!("{} jouait sans qu'on l'entende (crossfader ou volume) : je le remonte", deck_letter(cd)));
            return;
        }
        if p.quiet > 4.0 {
            p.quiet = 0.0;
            start = ((master + 1.5) / 4.0).ceil() * 4.0;
            n.start = Some(start);
            p.note("blanc de plus de 4 s : j'enchaîne tout de suite");
            return;
        }
        if start - master < 1.5 {
            // Raté (le DJ a déplacé la lecture, une boucle…) : la prochaine mesure.
            n.start = Some(((master + 1.5) / 4.0).ceil() * 4.0);
            return;
        }
        if start - master >= 5.5 {
            return;
        }
        let (to, request) = (n.deck, n.request);
        let in_bpm = self.media[to].as_ref().map_or(0.0, |m| m.meta.bpm);
        if t.tempo_jump {
            self.jump_tempo = Some(in_bpm as f32);
        }
        let ok = self.transition(t.kind, (Some(cd), Some(to)), Some(t.bars), shared);
        self.jump_tempo = None;
        if !ok {
            p.note("transition refusée : nouvel essai 4 mesures plus tard");
            if let Some(n) = p.next.as_mut() {
                n.start = Some(start + 16.0);
            }
            return;
        }
        if !t.tempo_jump {
            p.glide = Some(in_bpm);
        }
        p.mixes += 1;
        if let Some(m) = &self.media[cd] {
            p.played.push(m.path.clone());
        }
        if let Some(m) = &self.media[to] {
            p.played.push(m.path.clone());
        }
        self.pilot_fx(p.fx, t.kind);
        if let Some(id) = request
            && let Some(srv) = &self.crowd
            && let Ok(mut b) = srv.board.lock()
            && let Some(r) = b.reqs.iter_mut().find(|r| r.id == id)
        {
            r.played = true;
            p.note(format!("demande #{id} exaucée"));
        }
        p.holding = false;
        p.skip.clear();
        p.next = None;
    }

    /// Que le deck `d` s'entende : volume remonté, crossfader de son côté.
    pub(crate) fn pilot_audible(&mut self, d: usize, shared: &Shared) {
        if self.strips[d].vol < 0.05 {
            self.set_vol(d, 0.8);
        }
        if !self.audible(d, shared) {
            match self.strips[d].assign {
                SIDE_A => self.set_xf(0.0, 0.0),
                SIDE_B => self.set_xf(1.0, 0.0),
                _ => {}
            }
        }
    }

    /// Rien ne joue : on lance le morceau prêt, sinon on en charge un.
    pub(crate) fn pilot_restart(&mut self, p: &mut Pilot, shared: &Shared) {
        if (0..DECKS).any(|d| self.media[d].as_ref().is_some_and(|m| m.loading) || shared.deck(d).waiting) {
            return;
        }
        let ready = (0..DECKS).find(|&d| self.input_deck != Some(d) && self.media[d].as_ref().is_some_and(|m| !self.tracklist.contains(&m.path) && !p.played.contains(&m.path)));
        if let Some(d) = ready {
            let (bpm, name) = self.media[d].as_ref().map(|m| (m.meta.bpm, m.name.clone())).unwrap_or_default();
            if bpm > 0.0 {
                let _ = self.tx.send(Cmd::Bpm { bpm: bpm as f32, bars: 0.0 });
            }
            self.deck_cmd(d, DeckOp::Toggle);
            self.pilot_audible(d, shared);
            if let Some(m) = &self.media[d] {
                p.played.push(m.path.clone());
            }
            p.note(format!("rien ne joue : « {name} » démarre sur {}", deck_letter(d)));
            p.next = None;
            return;
        }
        let Some((path, why, _)) = self.pilot_choose(p, shared) else {
            if !p.starved {
                p.starved = true;
                p.note("rien à jouer : la bibliothèque est vide ou pas encore analysée");
            }
            return;
        };
        let d = self.free_deck(shared).unwrap_or(0);
        match self.load_checked(d, &path, shared, false) {
            Ok(()) => {
                p.starved = false;
                p.note(format!("j'ouvre avec « {} » sur {} — {why}", title_of(&path), deck_letter(d)));
            }
            Err(e) => {
                p.note(format!("✗ « {} » : {e}", title_of(&path)));
                p.skip.push(path);
            }
        }
    }

    /// Animations dosées sur la transition qui vient de partir.
    pub(crate) fn pilot_fx(&mut self, level: u8, kind: &str) {
        let Some((from, to, b0, end)) = self.mixing else { return };
        if level == 0 || !matches!(kind, "fondu" | "filtre") {
            return;
        }
        // 1 : l'écho prend la fin du morceau qui sort, sa traîne passe sous le suivant.
        self.timed((end - 4.0).max(b0), Timed::Deck(from, DeckOp::Echo { send: 0.35, fb: 0.45, beats: 0.75 }));
        self.timed(end + 8.0, Timed::Deck(from, DeckOp::Echo { send: 0.0, fb: 0.45, beats: 0.75 }));
        if level >= 2 && kind == "fondu" {
            // 2 : le suivant entre filtré (passe-bas) et s'ouvre sur la première moitié.
            let half = ((end - b0) / 2.0).max(4.0);
            let steps = (half / 4.0).ceil() as usize;
            self.timed_filter(b0, to, -0.55);
            for k in 1..=steps {
                self.timed_filter(b0 + k as f64 * half / steps as f64, to, -0.55 * (1.0 - k as f32 / steps as f32));
            }
        }
        if level >= 3 && kind == "fondu" {
            // 3 : un éclat de reverb du master quand les basses changent de morceau.
            let mid = b0 + (((end - b0) / 2.0) / 4.0).round() * 4.0;
            let (was_on, amt, beats) = self.mfx[1];
            self.timed(mid, Timed::Mfx { slot: 1, on: true, amt: 0.5, beats: crate::engine::MFX[1].1 });
            self.timed(mid + 4.0, Timed::Mfx { slot: 1, on: was_on, amt, beats });
        }
    }

    /// `pilote ?` : réglages, le suivant prévu, les dernières décisions.
    pub fn pilot_show(&self, shared: &Shared) {
        let Some(p) = &self.pilot else {
            say("  pilote coupé — `pilote on` : Platine choisit, charge et enchaîne seule");
            return;
        };
        let mut s = format!("  pilote {} · animations {}/3", p.style.label(), p.fx);
        if let Some(n) = &p.next {
            s.push_str(&format!("\n  ensuite « {} » ({}) — {}", n.name, deck_letter(n.deck), n.why));
            if let (Some(t), Some(start)) = (&n.plan, n.start) {
                let wait = (start - shared.pos_now() * 4.0) * 60.0 / shared.bpm().max(1.0) as f64;
                s.push_str(&format!("\n  {} sur {} mesure(s) dans {} — {}", t.kind, t.bars, clock(wait), t.why));
            }
        }
        for r in self.pilot_rules.describe() {
            s.push_str(&format!("\n  règle — {r}"));
        }
        for l in p.log.iter().rev().take(8).rev() {
            s.push_str(&format!("\n   {l}"));
        }
        say(s);
    }

    /// Les règles gardées à la dernière soirée (aucune si le fichier manque).
    pub fn pilot_rules_read(file: &Path) -> crate::pilot::Rules {
        std::fs::read_to_string(file).map(|t| crate::pilot::Rules::parse(&t, |k| k != "auto" && TRANSITIONS.contains(&k))).unwrap_or_default()
    }

    /// Garde les règles pour la prochaine soirée ; le fichier disparaît quand il n'y a plus rien à garder.
    fn pilot_rules_save(&self) {
        let file = &self.pilot_rules_file;
        if file.as_os_str().is_empty() {
            return;
        }
        let text = self.pilot_rules.text();
        let res = if text.is_empty() {
            match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            }
        } else {
            file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(file, text))
        };
        if let Err(e) = res {
            say(format!("  ⚠ règles du pilote : pas gardées pour la prochaine fois ({e}), mais elles comptent ce soir"));
        }
    }

    /// Au lancement : rappelle les règles reprises de la dernière soirée.
    pub fn pilot_rules_recall(&self) {
        let d = self.pilot_rules.describe();
        if !d.is_empty() {
            say(format!("  pilote : règles reprises de la dernière fois — {} (`pilote regles off` les efface)", d.join(" · ")));
        }
    }

    /// `pilote interdit|autorise|seulement|bpm|evite|prefere|verrou|regles|simule …` : les règles du pilote.
    pub fn pilot_rules_cmd(&mut self, args: &[&str], shared: &Shared) {
        let words = |v: &[&str]| v.iter().map(|w| crate::library::fold(w)).filter(|w| !w.is_empty()).collect::<Vec<String>>();
        let kinds = |v: &[&str]| -> Result<Vec<String>, String> {
            v.iter()
                .map(|w| {
                    let w = crate::library::fold(w);
                    if TRANSITIONS.contains(&w.as_str()) && w != "auto" {
                        Ok(w)
                    } else {
                        Err(format!("transition inconnue '{w}'{}", lang::did_you_mean(&w, TRANSITIONS.iter().copied().filter(|k| *k != "auto"))))
                    }
                })
                .collect()
        };
        let head = args.first().map(|w| crate::library::fold(w)).unwrap_or_default();
        let tail = args.get(1..).unwrap_or(&[]);
        let r = &mut self.pilot_rules;
        let msg: Result<String, String> = match (head.as_str(), tail) {
            ("interdit" | "interdire", rest) if !rest.is_empty() => kinds(rest).map(|ks| {
                for k in ks {
                    if !r.banned.contains(&k) {
                        r.banned.push(k);
                    }
                }
                format!("transitions interdites : {}", r.banned.join(", "))
            }),
            ("autorise" | "autoriser", rest) if !rest.is_empty() => kinds(rest).map(|ks| {
                r.banned.retain(|b| !ks.contains(b));
                if r.banned.is_empty() { "plus aucune transition interdite".into() } else { format!("transitions interdites : {}", r.banned.join(", ")) }
            }),
            ("seulement", ["off" | "tout"] | []) => {
                r.only.clear();
                Ok("toutes les transitions sont permises".into())
            }
            ("seulement", rest) => kinds(rest).map(|ks| {
                r.only = ks;
                format!("seulement : {}", r.only.join(", "))
            }),
            ("bpm", ["off"]) => {
                r.bpm = None;
                Ok("plus de limite de tempo".into())
            }
            ("bpm", [lo, hi]) => match (lo.replace(',', ".").parse::<f64>(), hi.replace(',', ".").parse::<f64>()) {
                (Ok(a), Ok(b)) if a > 0.0 && b > 0.0 && (20.0..=400.0).contains(&a.min(b)) && a.max(b) <= 400.0 => {
                    r.bpm = Some((a.min(b), a.max(b)));
                    Ok(format!("morceaux entre {:.0} et {:.0} bpm (double et moitié compris ; les morceaux pas encore analysés attendent)", a.min(b), a.max(b)))
                }
                _ => Err("usage : pilote bpm 120 130 | pilote bpm off".into()),
            },
            ("evite" | "eviter", ["off"]) => {
                r.avoid.clear();
                Ok("plus rien d'évité".into())
            }
            ("evite" | "eviter", rest) if !rest.is_empty() => {
                r.avoid.push(words(rest).join(" "));
                Ok(format!("évite : {}", r.avoid.join(", ")))
            }
            ("prefere" | "preferer", ["off"]) => {
                r.prefer.clear();
                Ok("plus de préférence".into())
            }
            ("prefere" | "preferer", rest) if !rest.is_empty() => {
                r.prefer.push(words(rest).join(" "));
                Ok(format!("préfère : {}", r.prefer.join(", ")))
            }
            ("verrou" | "verrouille" | "verrous" | "lock", ["off"]) => {
                r.decks = [false; 4];
                r.tempo = false;
                r.key = false;
                Ok("plus aucun verrou".into())
            }
            ("verrou" | "verrouille" | "lock", [what]) => {
                let w = crate::library::fold(what);
                match w.as_str() {
                    "a" | "b" | "c" | "d" => {
                        let d = (w.as_bytes()[0] - b'a') as usize;
                        r.decks[d] = !r.decks[d];
                        Ok(format!("deck {} {}", deck_letter(d), if r.decks[d] { "verrouillé pour cette soirée : le pilote n'y charge plus rien" } else { "déverrouillé" }))
                    }
                    "tempo" => {
                        r.tempo = !r.tempo;
                        Ok(if r.tempo { "tempo verrouillé : pas de glissement ni de pont de tempo".into() } else { "tempo déverrouillé".into() })
                    }
                    "ton" | "tonalite" | "key" => {
                        r.key = !r.key;
                        Ok(if r.key { "ton verrouillé : le pilote ne transpose plus".into() } else { "ton déverrouillé".into() })
                    }
                    _ => Err("usage : pilote verrou a|b|c|d|tempo|ton | pilote verrou off".into()),
                }
            }
            ("regles", []) => {
                let d = r.describe();
                say(format!("  pilote : {}", if d.is_empty() { "aucune règle — le pilote choisit librement".into() } else { format!("{}\n  (gardées d'une soirée à l'autre, sauf les verrous de deck)", d.join("\n  ")) }));
                return;
            }
            ("regles", ["off"]) => {
                *r = Default::default();
                Ok("règles effacées".into())
            }
            ("simule" | "simuler", [] | [_]) => {
                let n = tail.first().and_then(|n| n.parse::<usize>().ok()).unwrap_or(5).clamp(1, 30);
                self.pilot_simulate(n, shared);
                return;
            }
            _ => Err("règles : pilote interdit|autorise TRANSITION… | seulement TRANSITION…|off | bpm MIN MAX|off | evite MOTS|off | prefere MOTS|off | verrou a|b|c|d|tempo|ton|off | regles [off] | simule [N]".into()),
        };
        match msg {
            Ok(m) => {
                say(format!("  pilote : {m}"));
                self.pilot_rules_save();
                // La prochaine transition est recalculée avec les nouvelles règles.
                if let Some(p) = self.pilot.as_mut() {
                    p.next.iter_mut().filter(|n| n.start.is_none()).for_each(|n| n.plan = None);
                }
            }
            Err(e) => say(format!("  ✗ {e}")),
        }
    }

    /// `pilote simule N` : ce que le pilote choisirait ensuite, avec les règles, sans rien charger.
    pub(crate) fn pilot_simulate(&self, n: usize, shared: &Shared) {
        let style = self.pilot.as_ref().map_or(crate::pilot::Style::Equilibre, |p| p.style);
        let loaded = |path: &Path| self.media.iter().flatten().any(|m| m.path == path);
        let lib: Vec<&crate::library::Entry> = self.library.iter().filter(|e| !self.tracklist.contains(&e.path) && !loaded(&e.path)).collect();
        let bpms: Vec<f64> = lib.iter().filter_map(|e| e.bpm()).collect();
        let range = if bpms.is_empty() { (120.0, 130.0) } else { (bpms.iter().copied().fold(f64::MAX, f64::min), bpms.iter().copied().fold(0.0, f64::max)) };
        let cur = self.mix_target(shared);
        let start_energy = cur
            .as_ref()
            .and_then(|(d, _)| {
                let path = &self.media[*d].as_ref()?.path;
                self.library.iter().find(|e| e.path == *path).map(|e| crate::plan::energy_of(e, range))
            })
            .unwrap_or(2.5);
        let energy = |e: &crate::library::Entry| crate::plan::energy_of(e, range);
        let picks = crate::pilot::simulate(&lib, &energy, cur.map(|c| c.1), start_energy, style, &self.pilot_rules, n);
        if picks.is_empty() {
            let refused = lib.iter().filter(|e| self.pilot_rules.allows(e).is_err()).count();
            say(format!("  simulation : rien à proposer ({} morceau(x) écarté(s) par les règles)", refused));
            return;
        }
        let mut s = format!("  simulation du pilote ({}, {} choix, rien n'est chargé) :", style.label(), picks.len());
        for (k, (i, why)) in picks.iter().enumerate() {
            let e = lib[*i];
            let info = match (e.bpm(), e.key()) {
                (Some(b), Some(key)) => format!("{b:.1} bpm · {key}"),
                (Some(b), None) => format!("{b:.1} bpm"),
                _ => "pas analysé".into(),
            };
            s.push_str(&format!("\n   {}. {} ({info}) — {why}", k + 1, e.name));
        }
        say(s);
    }

    /// `pilote maintenant | prolonger | autre`.
    /// Le script `.mix` de l'essai de la transition que le pilote a prévue : l'état d'ici, mais le
    /// morceau qui sort placé là où il sera quand elle partira (sa mesure de sortie) et celui qui
    /// entre sur sa mesure d'entrée ; puis la transition elle-même, avec son saut de tempo s'il y
    /// en a un. Rend le script, sa durée et ce qui est essayé.
    pub fn pilot_rehearse_script(&mut self, shared: &Shared) -> Option<(String, f64, String)> {
        let Some(p) = self.pilot.as_ref() else {
            say("  pilote coupé (`pilote on`)");
            return None;
        };
        let Some((nd, t)) = p.next.as_ref().and_then(|n| Some((n.deck, n.plan.clone()?))) else {
            say("  pilote : la prochaine transition n'est pas encore décidée (le suivant se charge, ou il n'y a rien à enchaîner) — `pilote ?` dit où il en est");
            return None;
        };
        let Some((cd, _)) = self.mix_target(shared) else {
            say("  pilote : rien ne joue, pas de transition à essayer");
            return None;
        };
        let (Some(outm), Some(inm)) = (self.media[cd].as_ref(), self.media[nd].as_ref().filter(|m| !m.loading)) else {
            say("  pilote : le suivant n'est pas encore prêt");
            return None;
        };
        let (out_meta, in_meta) = (outm.meta.clone(), inm.meta.clone());
        let what = format!("« {} » → « {} » : {} sur {} mesure{}, à la mesure {} du premier, mesure {} du second", outm.name, inm.name, t.kind, t.bars, if t.bars > 1.0 { "s" } else { "" }, t.out_bar + 1, t.in_bar + 1);
        // Temps du morceau par temps du maître (1 quand il est synchronisé).
        let v = shared.deck(cd);
        let ratio = if v.bpm > 0.0 && shared.bpm() > 0.0 { f64::from(v.bpm) / f64::from(shared.bpm()) } else { 1.0 };
        let (lo, li) = (deck_letter(cd).to_ascii_lowercase(), deck_letter(nd).to_ascii_lowercase());
        let (out_bar, in_bar) = (f64::from(t.out_bar), f64::from(t.in_bar));
        let jump = t.tempo_jump.then_some(in_meta.bpm as f32);
        let cues = move |lead: f64| {
            use crate::mixcode::op_text;
            let out_secs = out_meta.secs_at(out_bar * 4.0 - lead * ratio).max(0.0);
            let in_secs = in_meta.secs_at(in_bar * 4.0).max(0.0);
            vec![format!("{lo} {}", op_text(&DeckOp::Cue { secs: out_secs, play: true })), format!("{li} {}", op_text(&DeckOp::Cue { secs: in_secs, play: false }))]
        };
        let (src, secs) = self.rehearse_script_from(t.kind, (Some(cd), Some(nd)), Some(t.bars), jump, &cues, shared)?;
        Some((src, secs, what))
    }

    /// `pilote essai` : la transition que le pilote a prévue, rendue hors-ligne et jouée dans le
    /// casque avant qu'elle parte (la salle n'entend rien, la console ne bouge pas). Si elle ne
    /// plaît pas : `pilote autre`, `pilote prolonger`, ou une règle (`pilote interdit …`).
    pub fn pilot_rehearse(&mut self, shared: &Shared) {
        if self.rehearse_busy.load(Ordering::SeqCst) {
            say("  essai : un rendu est déjà en cours");
            return;
        }
        let Some((src, secs, what)) = self.pilot_rehearse_script(shared) else { return };
        say(format!("  🎧 pilote, essai de {what}"));
        self.rehearse_play(src, secs);
    }

    pub fn pilot_cmd(&mut self, what: &str, shared: &Shared) {
        let Some(mut p) = self.pilot.take() else {
            say("  pilote coupé (`pilote on`)");
            return;
        };
        let master = shared.pos_now() * 4.0;
        match what {
            "maintenant" => match p.next.as_mut() {
                Some(n) if n.plan.is_some() => {
                    n.start = Some(((master + 1.5) / 4.0).ceil() * 4.0);
                    p.note("tout de suite : la transition part à la prochaine mesure");
                }
                _ => say("  pilote : le suivant n'est pas encore prêt"),
            },
            "prolonger" => {
                let room = self.mix_target(shared).and_then(|(d, _)| {
                    let m = self.media[d].as_ref()?;
                    Some(m.meta.beat_at(m.secs) - m.meta.beat_at(shared.deck(d).secs))
                });
                match (p.next.as_mut(), room) {
                    (Some(n), Some(left)) if n.plan.is_some() => {
                        let start = n.start.unwrap_or(master);
                        let bars = n.plan.as_ref().map_or(0.0, |t| t.bars as f64);
                        if start - master + 32.0 + bars * 4.0 <= left {
                            n.start = Some(start + 32.0);
                            p.note("on reste 8 mesures de plus sur ce morceau");
                        } else {
                            say("  pilote : plus assez de morceau pour prolonger (une boucle `loop` le peut)");
                        }
                    }
                    _ => say("  pilote : rien de prévu à repousser pour l'instant"),
                }
            }
            "autre" => match p.next.take() {
                Some(n) => {
                    p.skip.push(n.path.clone());
                    if !shared.deck(n.deck).playing {
                        self.eject(n.deck);
                    }
                    p.note(format!("pas « {} » : j'en cherche un autre", n.name));
                }
                None => say("  pilote : pas encore de suivant choisi"),
            },
            _ => {}
        }
        self.pilot = Some(p);
    }

    // ─── Plan de soirée ────────────────────────────────────────────────────

    /// Relit le plan gardé (au démarrage).
    pub fn plan_load(&mut self) {
        if let Some((curve, total, started, items)) = std::fs::read_to_string(&self.plan_file).ok().as_deref().and_then(crate::plan::parse) {
            self.plan = Some(Plan { curve, total, started, items });
        }
    }

    pub(crate) fn plan_save(&self) {
        let text = self.plan.as_ref().map(|p| crate::plan::to_text(p.curve, p.total, p.started, &p.items));
        if let Some(dir) = self.plan_file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let r = match text {
            Some(t) => std::fs::write(&self.plan_file, t),
            None => std::fs::remove_file(&self.plan_file).or(Ok(())),
        };
        if let Err(e) = r {
            say(format!("  ✗ plan non enregistré : {e}"));
        }
    }

    /// Prépare la soirée : `minutes` de musique qui suivent la courbe, depuis la bibliothèque ou une liste.
    /// La file d'attente est remplacée par le plan.
    pub fn plan_build(&mut self, minutes: f64, curve: crate::plan::Curve, list: Option<&str>, shared: &Shared) -> bool {
        let only = match list {
            Some(name) => match self.find_crate(name) {
                Some(c) => Some(c.paths.clone()),
                None => {
                    say(format!("  liste « {name} » introuvable (`list` les montre)"));
                    return false;
                }
            },
            None => None,
        };
        let pool: Vec<&crate::library::Entry> = self.library.iter().filter(|e| only.as_ref().is_none_or(|o| o.contains(&e.path))).collect();
        let skip = |p: &Path| self.tracklist.contains(p) || self.media.iter().flatten().any(|m| m.path == p);
        let start = self.mix_target(shared).map(|(_, t)| t);
        let total = minutes.clamp(10.0, 720.0) * 60.0;
        let items = crate::plan::build(&pool, start, total, curve, &skip);
        if items.is_empty() {
            say("  plan : aucun morceau analysé à proposer (laisse la bibliothèque finir son analyse, ou choisis une autre liste)");
            return false;
        }
        let planned = items.last().map_or(0.0, |i| i.at + i.len);
        let short = planned < total - 300.0;
        self.queue = items.iter().map(|i| i.path.clone()).collect();
        self.queue_save();
        let started = self.mix_target(shared).is_some().then(unix_now);
        self.plan = Some(Plan { curve, total, started, items });
        self.plan_save();
        say(format!(
            "  plan de soirée : {} morceaux, {} en {} — la file d'attente le suit{}",
            self.queue.len(),
            fmt_minutes(planned),
            curve.label(),
            if short { " (pas assez de morceaux pour toute la durée)" } else { "" }
        ));
        true
    }

    pub fn plan_off(&mut self) {
        if self.plan.take().is_some() {
            self.plan_save();
            say("  plan de soirée terminé (la file d'attente reste)");
        }
    }

    /// Où en est la soirée par rapport au plan.
    pub fn plan_status(&self, shared: &Shared) -> Option<PlanStatus> {
        let p = self.plan.as_ref()?;
        let elapsed = p.started.map_or(0.0, |s| unix_now().saturating_sub(s) as f64);
        let cur = self.mix_target(shared).and_then(|(d, _)| {
            let path = &self.media[d].as_ref()?.path;
            let i = p.items.iter().position(|it| it.path == *path)?;
            Some((i, shared.deck(d).secs))
        });
        let delta = match (p.started, cur) {
            (Some(_), Some((i, pos))) => Some(elapsed - (p.items[i].at + pos.min(p.items[i].len))),
            _ => None,
        };
        let end = p.items.last().map_or(p.total, |i| i.at + i.len);
        Some(PlanStatus { elapsed, total: p.total, planned: end, delta, index: cur.map(|c| c.0), want: p.curve.at(elapsed / p.total) })
    }

    pub fn show_plan(&self, shared: &Shared) {
        let (Some(p), Some(st)) = (&self.plan, self.plan_status(shared)) else {
            say("  pas de plan : `plan 120 montee` (minutes, courbe montee|plateau|vague, [@liste]) remplit la file pour la soirée");
            return;
        };
        let mut s = format!("  plan {} · {} prévues · {} passées", p.curve.label(), fmt_minutes(st.planned), fmt_minutes(st.elapsed));
        if let Some(d) = st.delta {
            s.push_str(&format!(" · {}", delta_text(d)));
        }
        if p.started.is_none() {
            s.push_str(" · commence quand le premier morceau joue");
        }
        for (i, it) in p.items.iter().enumerate().take(40) {
            let mark = if st.index == Some(i) { "▶" } else { " " };
            s.push_str(&format!("\n  {mark}{:>3} min  énergie {:.0}→{:.1}  {}", (it.at / 60.0) as u32, it.energy, it.want, title_of(&it.path)));
        }
        say(s);
    }

    /// Le plan démarre avec le premier morceau qui joue.
    pub(crate) fn plan_tick(&mut self, shared: &Shared) {
        if self.plan.as_ref().is_some_and(|p| p.started.is_none()) && self.mix_target(shared).is_some() {
            if let Some(p) = &mut self.plan {
                p.started = Some(unix_now());
            }
            self.plan_save();
            say("  ⏱ plan de soirée lancé");
        }
    }
}

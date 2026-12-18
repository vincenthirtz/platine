//! Cartes son : sortie, casque, entrée, gardien des flux, enregistreur.

use super::*;

/// Ouvre l'entrée audio. `pc` ou `pc:<sortie>` : capte ce que joue une sortie du PC (loopback WASAPI).
pub(crate) fn open_input(spec: &str, sr: u32, out_name: &str) -> Result<(Stream, String, rtrb::Consumer<f32>, Arc<Health>), String> {
    let loop_spec = if spec == "pc" { Some("") } else { spec.strip_prefix("pc:") };
    let (dev, name, sup) = match loop_spec {
        Some(out) => {
            let (dev, name) = if out.is_empty() {
                let d = cpal::default_host().default_output_device().ok_or("aucune sortie audio à capter")?;
                let n = d.description().map(|x| x.to_string()).unwrap_or_default();
                (d, n)
            } else {
                find_output(out)?
            };
            if name == out_name {
                return Err(format!(
                    "« {name} » est aussi la sortie de Platine : la capter ferait boucler le son. Envoie la musique du PC vers une autre sortie (ou un câble virtuel), ou choisis une autre sortie pour Platine avec --device"
                ));
            }
            let sup = dev.default_output_config().map_err(|e| e.to_string())?;
            (dev, format!("{name} (ce que joue le PC)"), sup)
        }
        None => {
            let (dev, name) = find_input(spec)?;
            let sup = dev.default_input_config().map_err(|e| e.to_string())?;
            (dev, name, sup)
        }
    };
    if sup.sample_rate() != sr {
        return Err(format!(
            "entrée « {name} » à {} Hz, sortie à {sr} Hz : règle-les sur la même fréquence (Paramètres son de Windows → Propriétés → Format)",
            sup.sample_rate()
        ));
    }
    let (prod, cons) = rtrb::RingBuffer::<f32>::new(sr as usize); // 500 ms stéréo
    let fmt = sup.sample_format();
    let cfg: StreamConfig = sup.into();
    let h = Arc::new(Health::default());
    let st = match fmt {
        SampleFormat::F32 => build_in::<f32>(&dev, cfg, prod, h.clone()),
        SampleFormat::I16 => build_in::<i16>(&dev, cfg, prod, h.clone()),
        SampleFormat::U16 => build_in::<u16>(&dev, cfg, prod, h.clone()),
        SampleFormat::I32 => build_in::<i32>(&dev, cfg, prod, h.clone()),
        SampleFormat::F64 => build_in::<f64>(&dev, cfg, prod, h.clone()),
        f => return Err(format!("format audio de l'entrée non géré : {f}")),
    }?;
    Ok((st, name, cons, h))
}

pub(crate) fn build_in<T>(device: &Device, config: StreamConfig, mut prod: rtrb::Producer<f32>, h: Arc<Health>) -> Result<Stream, String>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let ch = config.channels as usize;
    let h2 = h.clone();
    let mut age = LatencyMeter::new();
    device
        .build_input_stream(
            config,
            move |data: &[T], info: &cpal::InputCallbackInfo| {
                h.calls.fetch_add(1, Ordering::Relaxed);
                // L'âge du son à son arrivée : la carte date la capture du premier échantillon du paquet.
                let ts = info.timestamp();
                if let Some(l) = age.tick(ts.callback.checked_duration_since(ts.capture).map(|d| d.as_secs_f64())) {
                    crate::engine::INPUT_LAT_NS.store((l * 1e9) as u64, Ordering::Relaxed);
                }
                for fr in data.chunks(ch) {
                    let l = <f32 as FromSample<T>>::from_sample_(fr[0]);
                    let r = if ch > 1 { <f32 as FromSample<T>>::from_sample_(fr[1]) } else { l };
                    if prod.slots() >= 2 {
                        let _ = prod.push(l);
                        let _ = prod.push(r);
                    } else {
                        crate::engine::INPUT_DROPS.fetch_add(1, Ordering::Relaxed);
                    }
                }
            },
            move |e| {
                h2.err.store(true, Ordering::Relaxed);
                say(format!("  ! entrée audio : {e}"));
            },
            None,
        )
        .map_err(|e| e.to_string())
}

/// Entrée audio par numéro ou morceau de nom.
pub(crate) fn find_input(spec: &str) -> Result<(Device, String), String> {
    let host = cpal::default_host();
    let devs: Vec<(Device, String)> = host
        .input_devices()
        .map_err(|e| e.to_string())?
        .map(|d| {
            let n = d.description().map(|x| x.to_string()).unwrap_or_default();
            (d, n)
        })
        .collect();
    if let Ok(i) = spec.parse::<usize>() {
        return devs.into_iter().nth(i).ok_or_else(|| format!("entrée {i} introuvable (voir `platine devices`)"));
    }
    let s = spec.to_lowercase();
    devs.into_iter().find(|(_, n)| n.to_lowercase().contains(&s)).ok_or_else(|| format!("aucune entrée audio ne contient '{spec}' (voir `platine devices`)"))
}

/// Ce que possède le thread audio. Le verrou n'est jamais disputé : seul le flux en cours le
/// prend (`try_lock`, sans attente) ; après une coupure, un nouveau flux le reprend.
pub(crate) struct AudioCore {
    pub(crate) engine: Engine,
    pub(crate) rx: rtrb::Consumer<Cmd>,
    pub(crate) rec: Option<rtrb::Producer<f32>>,
    pub(crate) buf: Vec<f32>,
}

/// Ouvre la sortie (numéro `spec`, sinon celle par défaut) à la fréquence du moteur.
pub(crate) fn open_output(spec: Option<&str>, want_sr: u32, core: &Arc<Mutex<AudioCore>>, shared: &Arc<Shared>, lost: &Arc<AtomicBool>) -> Result<(Stream, String), String> {
    let (device, name) = output_device(spec)?;
    let sup = device.default_output_config().map_err(|e| e.to_string())?;
    if sup.sample_rate() != want_sr {
        return Err(format!("« {name} » est à {} Hz, Platine tourne à {want_sr} Hz", sup.sample_rate()));
    }
    let format = sup.sample_format();
    let config: StreamConfig = sup.into();
    let (c, s, l) = (core.clone(), shared.clone(), lost.clone());
    let stream = match format {
        SampleFormat::F32 => build::<f32>(&device, config, c, s, l),
        SampleFormat::I16 => build::<i16>(&device, config, c, s, l),
        SampleFormat::U16 => build::<u16>(&device, config, c, s, l),
        SampleFormat::I32 => build::<i32>(&device, config, c, s, l),
        SampleFormat::F64 => build::<f64>(&device, config, c, s, l),
        f => return Err(format!("format audio non géré : {f}")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok((stream, name))
}

/// Gardien des sorties audio (thread à part) : il tient la sortie principale et le casque.
/// Si la carte son décroche (erreur, ou plus aucun bloc demandé pendant 2 s), il rouvre la même
/// sortie dès qu'elle revient ; sur demande (`sortie`, `casque`), il passe sur une autre en direct.
/// Le set continue d'avancer dans le moteur : on retombe dans la musique là où elle en est.
pub(crate) struct Keeper {
    /// Sortie principale demandée (None : celle par défaut) et son nom.
    pub(crate) spec: Option<String>,
    pub(crate) name: String,
    pub(crate) want_sr: u32,
    pub(crate) core: Arc<Mutex<AudioCore>>,
    pub(crate) shared: Arc<Shared>,
    pub(crate) stop: Arc<AtomicBool>,
    pub(crate) cue: Option<Stream>,
    pub(crate) cue_name: Option<String>,
    /// Surveillance du casque ; depuis combien de tours (250 ms) il est perdu.
    pub(crate) cue_watch: Option<Watch>,
    pub(crate) cue_down: Option<u32>,
    /// L'entrée audio (platine vinyle, micro, ce que joue le PC), rouverte elle aussi.
    pub(crate) input: Option<Stream>,
    pub(crate) input_spec: Option<String>,
    pub(crate) input_watch: Option<Watch>,
    pub(crate) input_down: Option<u32>,
    pub(crate) switch: Receiver<OutReq>,
    pub(crate) console: Arc<OnceLock<Weak<Mutex<Control>>>>,
}

impl Keeper {
    pub(crate) fn run(mut self, ready: Sender<Result<(), String>>) {
        let lost = Arc::new(AtomicBool::new(false));
        let mut stream = match open_output(self.spec.as_deref(), self.want_sr, &self.core, &self.shared, &lost) {
            Ok((s, name)) => {
                self.name = name;
                let _ = ready.send(Ok(()));
                Some(s)
            }
            Err(e) => {
                let _ = ready.send(Err(e));
                return;
            }
        };
        let (mut seen, mut still) = (self.shared.callbacks.load(Ordering::Relaxed), 0u32);
        while !self.stop.load(Ordering::Relaxed) {
            match self.switch.recv_timeout(Duration::from_millis(250)) {
                Ok(req) => {
                    self.on_request(req, &mut stream, &lost);
                    (seen, still) = (self.shared.callbacks.load(Ordering::Relaxed), 0);
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => thread::sleep(Duration::from_millis(250)),
            }
            self.watch_cue();
            self.watch_input();
            let n = self.shared.callbacks.load(Ordering::Relaxed);
            if n != seen {
                (seen, still) = (n, 0);
            } else {
                still += 1;
            }
            if !lost.swap(false, Ordering::Relaxed) && still < 8 {
                continue;
            }
            say("  ! sortie audio perdue : reconnexion… (le set continue)");
            drop(stream.take());
            let mut tries = 0u32;
            while !self.stop.load(Ordering::Relaxed) {
                match open_output(self.spec.as_deref(), self.want_sr, &self.core, &self.shared, &lost) {
                    Ok((s, name)) => {
                        say(format!("  ✓ son rétabli sur « {name} »"));
                        stream = Some(s);
                        break;
                    }
                    Err(e) => {
                        if tries.is_multiple_of(10) {
                            say(format!("  … sortie audio indisponible ({e}) : nouvel essai chaque seconde"));
                        }
                        tries += 1;
                        thread::sleep(Duration::from_secs(1));
                    }
                }
            }
            (seen, still) = (self.shared.callbacks.load(Ordering::Relaxed), 0);
        }
        drop(stream);
        drop(self.cue.take());
        drop(self.input.take());
    }

    /// Casque perdu (débranché, veille Bluetooth…) : on le rouvre chaque seconde, sans toucher au son de la salle.
    pub(crate) fn watch_cue(&mut self) {
        if let Some(down) = self.cue_down.as_mut() {
            *down += 1;
            if !(*down).is_multiple_of(4) {
                return;
            }
            let Some(spec) = self.cue_name.clone() else {
                self.cue_down = None;
                return;
            };
            match open_cue(&spec, self.want_sr) {
                Ok((st, name, prod, h)) => {
                    self.core.lock().unwrap().engine.set_cue_output(prod);
                    self.cue = Some(st);
                    self.cue_watch = Some(Watch::new(h));
                    self.cue_down = None;
                    say(format!("  ✓ casque rétabli : « {name} »"));
                }
                Err(e) if (*self.cue_down.as_ref().unwrap_or(&0)).is_multiple_of(40) => say(format!("  … casque indisponible ({e}) : nouvel essai chaque seconde")),
                Err(_) => {}
            }
            return;
        }
        if self.cue.is_some() && self.cue_watch.as_mut().is_some_and(Watch::lost) {
            say("  ! casque perdu : reconnexion… (la salle continue)");
            drop(self.cue.take());
            self.cue_watch = None;
            self.cue_down = Some(0);
        }
    }

    /// Entrée audio perdue : même chose ; le deck d'entrée reprend dès qu'elle revient.
    pub(crate) fn watch_input(&mut self) {
        if let Some(down) = self.input_down.as_mut() {
            *down += 1;
            if !(*down).is_multiple_of(4) {
                return;
            }
            let n = *down;
            let Some(spec) = self.input_spec.clone() else {
                self.input_down = None;
                return;
            };
            match open_input(&spec, self.want_sr, &self.name) {
                Ok((st, name, cons, h)) => match st.play() {
                    Ok(()) => {
                        self.core.lock().unwrap().engine.replace_input(cons);
                        self.input = Some(st);
                        self.input_watch = Some(Watch::new(h));
                        self.input_down = None;
                        say(format!("  ✓ entrée audio rétablie : « {name} »"));
                    }
                    Err(e) if n.is_multiple_of(40) => say(format!("  … entrée audio indisponible ({e})")),
                    Err(_) => {}
                },
                Err(e) if n.is_multiple_of(40) => say(format!("  … entrée audio indisponible ({e}) : nouvel essai chaque seconde")),
                Err(_) => {}
            }
            return;
        }
        if self.input.is_some() && self.input_watch.as_mut().is_some_and(Watch::lost) {
            say("  ! entrée audio perdue : reconnexion… (le reste continue)");
            drop(self.input.take());
            self.input_watch = None;
            self.input_down = Some(0);
        }
    }

    /// Changement de sortie demandé : la nouvelle s'ouvre d'abord, l'ancienne se ferme ensuite
    /// (au pire un bloc de silence). En cas d'échec, on garde celle qui marche.
    pub(crate) fn on_request(&mut self, req: OutReq, stream: &mut Option<Stream>, lost: &Arc<AtomicBool>) {
        match req {
            OutReq::Main(spec) => match open_output(spec.as_deref(), self.want_sr, &self.core, &self.shared, lost) {
                Ok((s, name)) => {
                    drop(stream.replace(s));
                    say(format!("  ✓ sortie principale : « {name} »"));
                    self.spec = spec.map(|_| name.clone());
                    self.name = name;
                }
                Err(e) => say(format!("  ✗ sortie : {e} — on reste sur « {} »", self.name)),
            },
            OutReq::Cue(Some(spec)) => match open_cue(&spec, self.want_sr) {
                Ok((st, name, prod, h)) => {
                    // Le verrou du moteur, un instant : le thread audio joue un bloc de silence au pire.
                    self.core.lock().unwrap().engine.set_cue_output(prod);
                    drop(self.cue.replace(st));
                    self.cue_watch = Some(Watch::new(h));
                    self.cue_down = None;
                    say(format!("  ✓ casque : « {name} » (`cue a` pour pré-écouter un deck)"));
                    self.cue_name = Some(name);
                }
                Err(e) => say(format!("  ✗ casque : {e}")),
            },
            OutReq::Cue(None) => {
                self.core.lock().unwrap().engine.clear_cue_output();
                drop(self.cue.take());
                self.cue_watch = None;
                self.cue_down = None;
                self.cue_name = None;
                say("  casque débranché de Platine");
            }
        }
        // La console connaît les noms ; le choix est retenu pour les prochaines soirées.
        if let Some(c) = self.console.get().and_then(Weak::upgrade) {
            let mut c = c.lock().unwrap();
            c.out_name = self.name.clone();
            if c.cue_name.is_some() && self.cue_name.is_none() {
                c.cue = CueTarget::Off;
                let _ = c.tx.send(Cmd::Cue(CueTarget::Off));
            }
            c.cue_name = self.cue_name.clone();
        }
        SavedOutputs { main: self.spec.clone(), cue: self.cue_name.clone() }.save();
    }
}

/// Un rappel de la carte son est en retard s'il arrive plus de deux fois la durée du bloc
/// précédent après lui (avec 3 ms de marge pour l'ordonnanceur de Windows).
pub(crate) fn late_callback(gap: f32, prev_dur: f32) -> bool {
    gap > 2.0 * prev_dur + 0.003
}

/// Santé d'un flux secondaire (casque, entrée) : ses rappels et ses erreurs, vus par le gardien.
#[derive(Default)]
pub(crate) struct Health {
    pub(crate) calls: AtomicU32,
    pub(crate) err: AtomicBool,
}

/// Le gardien regarde un flux toutes les 250 ms : perdu sur erreur, ou sans rappel pendant 2 s.
pub(crate) struct Watch {
    pub(crate) h: Arc<Health>,
    pub(crate) seen: u32,
    pub(crate) still: u32,
}

impl Watch {
    pub(crate) fn new(h: Arc<Health>) -> Watch {
        let seen = h.calls.load(Ordering::Relaxed);
        Watch { h, seen, still: 0 }
    }

    pub(crate) fn lost(&mut self) -> bool {
        let n = self.h.calls.load(Ordering::Relaxed);
        if n != self.seen {
            (self.seen, self.still) = (n, 0);
        } else {
            self.still += 1;
        }
        self.h.err.swap(false, Ordering::Relaxed) || self.still >= 8
    }
}

/// Surveille les retards des rappels, sauf pendant les 2 premières secondes d'un flux :
/// au démarrage, la carte son remplit ses tampons par à-coups, ce n'est pas un décrochage.
pub(crate) struct LateWatch {
    pub(crate) last: Option<(Instant, f32)>,
    pub(crate) played: f32,
}

impl LateWatch {
    pub(crate) const WARMUP: f32 = 2.0;

    pub(crate) fn new() -> LateWatch {
        LateWatch { last: None, played: 0.0 }
    }

    /// Un rappel commence à `now` pour un bloc de `dur` secondes : true s'il est en retard.
    pub(crate) fn tick(&mut self, now: Instant, dur: f32) -> bool {
        let late = self.played >= Self::WARMUP && self.last.is_some_and(|(prev, prev_dur)| late_callback(now.duration_since(prev).as_secs_f32(), prev_dur));
        self.last = Some((now, dur));
        self.played += dur;
        late
    }
}

/// Commandes que le fil audio peut avoir en attente (au-delà, le relais patiente).
pub(crate) const CMD_RING: usize = 1024;

/// Relais des commandes vers le fil audio. Tout le programme écrit dans un canal ordinaire
/// (plusieurs émetteurs, sans limite) ; ce fil les recopie dans un anneau préalloué que le fil
/// audio lit sans attendre, sans verrou et sans rien allouer ni libérer. Anneau plein (carte son
/// arrêtée) : le relais patiente, rien n'est perdu et l'ordre est gardé. Il s'arrête quand tous
/// les émetteurs ont disparu, ou quand plus personne ne lit l'anneau.
pub(crate) fn relay<T>(rx: Receiver<T>, mut ring: rtrb::Producer<T>) {
    for mut c in rx {
        loop {
            match ring.push(c) {
                Ok(()) => break,
                Err(rtrb::PushError::Full(back)) => {
                    if ring.is_abandoned() {
                        return;
                    }
                    c = back;
                    thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }
}

/// Vide un canal sans jamais s'y endormir : le fil audio, qui y écrit, n'a ainsi personne à
/// réveiller (réveiller un fil endormi prend un verrou et un appel au système).
pub(crate) fn drain<T>(rx: Receiver<T>, mut each: impl FnMut(T)) {
    loop {
        match rx.try_recv() {
            Ok(x) => each(x),
            Err(mpsc::TryRecvError::Empty) => thread::sleep(Duration::from_millis(5)),
            Err(mpsc::TryRecvError::Disconnected) => return,
        }
    }
}

/// La latence de sortie annoncée par la carte son à chaque rappel, lissée : la valeur brute
/// bouge d'un rappel à l'autre selon le remplissage du tampon, et l'horloge MIDI ou Link qui
/// s'en sert ne doit pas trembler.
pub(crate) struct LatencyMeter {
    avg: Option<f64>,
}

impl LatencyMeter {
    /// Au-delà, ce n'est pas une latence mais une mesure fausse.
    const MAX: f64 = 0.5;

    pub(crate) fn new() -> LatencyMeter {
        LatencyMeter { avg: None }
    }

    /// `raw` : la latence de ce rappel en secondes (None : la carte ne la donne pas). Rend la
    /// latence lissée, ou None tant qu'aucune mesure plausible n'est arrivée.
    pub(crate) fn tick(&mut self, raw: Option<f64>) -> Option<f64> {
        if let Some(l) = raw.filter(|l| l.is_finite() && *l > 0.0 && *l <= Self::MAX) {
            self.avg = Some(match self.avg {
                Some(a) => a + (l - a) * 0.05,
                None => l,
            });
        }
        self.avg
    }
}

pub(crate) fn build<T>(device: &Device, config: StreamConfig, core: Arc<Mutex<AudioCore>>, shared: Arc<Shared>, lost: Arc<AtomicBool>) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let ch = config.channels as usize;
    let sr = config.sample_rate as f32;
    const BLOCK: usize = 512;
    // Début et durée du rappel précédent : un rappel qui arrive bien après la fin du bloc
    // d'avant trahit un bloc manqué (craquement).
    let mut watch = LateWatch::new();
    let mut latency = LatencyMeter::new();
    device
        .build_output_stream(
            config,
            move |data: &mut [T], info: &cpal::OutputCallbackInfo| {
                let t0 = Instant::now();
                let mem0 = crate::alloc::compte();
                let frames = data.len() / ch;
                let dur = frames as f32 / sr;
                if watch.tick(t0, dur) {
                    shared.diag_count(crate::engine::Diag::LateCallback);
                }
                // Latence réelle : de ce rappel au moment où la carte son jouera ce qu'il calcule.
                let ts = info.timestamp();
                shared.set_output_latency(latency.tick(ts.playback.checked_duration_since(ts.callback).map(|d| d.as_secs_f64())));
                shared.block.store(frames as u32, Ordering::Relaxed);
                shared.callbacks.fetch_add(1, Ordering::Relaxed);
                let Ok(mut core) = core.try_lock() else {
                    shared.diag_count(crate::engine::Diag::SilentBlock);
                    data.fill(T::EQUILIBRIUM);
                    return;
                };
                let AudioCore { engine, rx, rec, buf } = &mut *core;
                let recording = shared.recording.load(Ordering::Relaxed);
                while let Ok(c) = rx.pop() {
                    engine.handle(c);
                }
                let (t0_ns, mut done) = (shared.ns_of(t0), 0usize);
                for chunk in data.chunks_mut(ch * BLOCK) {
                    let frames = chunk.len() / ch;
                    let b = &mut buf[..frames * 2];
                    engine.stamp(t0_ns + (done as f64 / sr as f64 * 1e9) as u64);
                    done += frames;
                    engine.process(b);
                    for (f, out) in chunk.chunks_mut(ch).enumerate() {
                        let (l, r) = (b[2 * f], b[2 * f + 1]);
                        if ch == 1 {
                            out[0] = T::from_sample((l + r) * 0.5);
                        } else {
                            out[0] = T::from_sample(l);
                            out[1] = T::from_sample(r);
                            for o in &mut out[2..] {
                                *o = T::from_sample(0.0);
                            }
                        }
                        if recording && let Some(p) = rec.as_mut() {
                            if p.slots() >= 2 {
                                let _ = p.push(l);
                                let _ = p.push(r);
                            } else {
                                shared.diag_count(crate::engine::Diag::RecDrop);
                            }
                        }
                    }
                }
                if frames > 0 {
                    shared.report_cpu(t0.elapsed().as_secs_f32() * sr / frames as f32);
                }
                // Le fil audio ne doit ni allouer ni libérer : si ça arrive, le diagnostic le dit.
                if crate::alloc::compte().calls_since(&mem0) > 0 {
                    shared.diag_count(crate::engine::Diag::AudioAlloc);
                }
            },
            move |e| {
                // Carte débranchée ou changée : le gardien rouvre la sortie.
                if matches!(e.kind(), cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::DeviceChanged) {
                    lost.store(true, Ordering::Relaxed);
                } else {
                    say(format!("  ! audio : {e}"));
                }
            },
            None,
        )
        .map_err(|e| e.to_string())
}

/// Sortie audio par numéro ou morceau de nom (comme les ports MIDI).
pub(crate) fn find_output(spec: &str) -> Result<(Device, String), String> {
    let host = cpal::default_host();
    let mut devs: Vec<(Device, String)> = host
        .output_devices()
        .map_err(|e| e.to_string())?
        .map(|d| {
            let n = d.description().map(|x| x.to_string()).unwrap_or_default();
            (d, n)
        })
        .collect();
    if let Ok(i) = spec.parse::<usize>() {
        return devs.into_iter().nth(i).ok_or_else(|| format!("sortie {i} introuvable (voir `platine devices`)"));
    }
    // Le nom exact d'abord (« Haut-parleurs » ne doit pas prendre « Haut-parleurs (2) »), sinon un morceau du nom.
    let s = spec.to_lowercase();
    if let Some(i) = devs.iter().position(|(_, n)| n.to_lowercase() == s) {
        return Ok(devs.swap_remove(i));
    }
    devs.into_iter().find(|(_, n)| n.to_lowercase().contains(&s)).ok_or_else(|| format!("aucune sortie audio ne contient '{spec}' (voir `platine devices`)"))
}

/// Ouvre le casque `spec` à la fréquence du moteur, déjà en lecture ; le moteur y écrira par le producteur rendu.
pub(crate) fn open_cue(spec: &str, want_sr: u32) -> Result<(Stream, String, rtrb::Producer<f32>, Arc<Health>), String> {
    let (dev, name) = find_output(spec)?;
    let sup = dev.default_output_config().map_err(|e| e.to_string())?;
    if sup.sample_rate() != want_sr {
        return Err(format!(
            "casque « {name} » à {} Hz, sortie principale à {want_sr} Hz : règle-les sur la même fréquence (Paramètres son de Windows → Propriétés → Format)",
            sup.sample_rate()
        ));
    }
    let (prod, cons) = rtrb::RingBuffer::<f32>::new(want_sr as usize / 5 * 2); // 200 ms
    let fmt = sup.sample_format();
    let ccfg: StreamConfig = sup.into();
    let h = Arc::new(Health::default());
    let st = match fmt {
        SampleFormat::F32 => build_cue::<f32>(&dev, ccfg, cons, h.clone()),
        SampleFormat::I16 => build_cue::<i16>(&dev, ccfg, cons, h.clone()),
        SampleFormat::U16 => build_cue::<u16>(&dev, ccfg, cons, h.clone()),
        SampleFormat::I32 => build_cue::<i32>(&dev, ccfg, cons, h.clone()),
        SampleFormat::F64 => build_cue::<f64>(&dev, ccfg, cons, h.clone()),
        f => return Err(format!("format audio du casque non géré : {f}")),
    }?;
    st.play().map_err(|e| e.to_string())?;
    Ok((st, name, prod, h))
}

/// Flux du casque : lit la pré-écoute poussée par le moteur. Si les deux cartes son
/// dérivent, on saute l'excédent (latence bornée) ou on joue du silence (tampon vide).
pub(crate) fn build_cue<T>(device: &Device, config: StreamConfig, mut cons: rtrb::Consumer<f32>, h: Arc<Health>) -> Result<Stream, String>
where
    T: SizedSample + FromSample<f32>,
{
    let ch = config.channels as usize;
    let max_lag = (config.sample_rate as usize / 20) * 2; // 50 ms
    let h2 = h.clone();
    device
        .build_output_stream(
            config,
            move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
                h.calls.fetch_add(1, Ordering::Relaxed);
                let want = data.len() / ch * 2;
                while cons.slots() > max_lag + want {
                    let _ = cons.pop();
                }
                for out in data.chunks_mut(ch) {
                    let l = cons.pop().unwrap_or(0.0);
                    let r = cons.pop().unwrap_or(0.0);
                    if ch == 1 {
                        out[0] = T::from_sample((l + r) * 0.5);
                    } else {
                        out[0] = T::from_sample(l);
                        out[1] = T::from_sample(r);
                        for o in &mut out[2..] {
                            *o = T::from_sample(0.0);
                        }
                    }
                }
            },
            move |e| {
                h2.err.store(true, Ordering::Relaxed);
                say(format!("  ! casque : {e}"));
            },
            None,
        )
        .map_err(|e| e.to_string())
}

/// Thread de l'enregistreur : vide le tampon circulaire dans le WAV en cours (`rec on` / `rec off`).
pub(crate) fn recorder(mut cons: rtrb::Consumer<f32>, rx: Receiver<RecMsg>, stop: Arc<AtomicBool>) {
    let mut w: Option<Wav> = None;
    let mut last_flush = Instant::now();
    let drain = |cons: &mut rtrb::Consumer<f32>, w: &mut Option<Wav>| {
        while let Ok(x) = cons.pop() {
            if let Some(w) = w.as_mut() {
                let _ = w.write_sample((x.clamp(-1.0, 1.0) * 32767.0) as i16);
            }
        }
    };
    loop {
        while let Ok(m) = rx.try_recv() {
            match m {
                RecMsg::Start(new) => {
                    drain(&mut cons, &mut w);
                    if let Some(old) = w.replace(new) {
                        let _ = old.finalize();
                    }
                }
                RecMsg::Stop => {
                    drain(&mut cons, &mut w);
                    if let Some(old) = w.take() {
                        let _ = old.finalize();
                    }
                }
            }
        }
        drain(&mut cons, &mut w);
        if stop.load(Ordering::Relaxed) && cons.slots() == 0 {
            break;
        }
        // Met l'en-tête à jour régulièrement : le fichier reste lisible même après un crash.
        if last_flush.elapsed() > Duration::from_secs(1) {
            if let Some(w) = w.as_mut() {
                let _ = w.flush();
            }
            last_flush = Instant::now();
        }
        thread::sleep(Duration::from_millis(20));
    }
    if let Some(w) = w {
        let _ = w.finalize();
    }
}

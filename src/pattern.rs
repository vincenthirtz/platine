//! Mini-notation des motifs, ex. `"bd*2 [~ sn] <hh oh>(3,8)"`.
//!
//! Un motif décrit UN cycle (= une mesure de 4 temps). Les pas d'une séquence
//! se partagent le cycle à parts égales ; les crochets subdivisent.
//!
//! | syntaxe      | sens                                            |
//! |--------------|-------------------------------------------------|
//! | `~`          | silence                                         |
//! | `[a b]`      | groupe (subdivise le pas)                       |
//! | `[a, b]`     | superposition (accords, polyrythmes)            |
//! | `<a b c>`    | alterne : un élément différent à chaque cycle   |
//! | `a*3`        | répète 3 fois dans le pas                       |
//! | `a/2`        | ralentit : s'étale sur 2 cycles                 |
//! | `a*1.5`      | vitesse fractionnaire : 3 passages en 2 cycles  |
//! | `a?` `a?0.3` | joue aléatoirement (50 % ou 30 % d'absence)     |
//! | `a(3,8,2)`   | rythme euclidien : 3 coups sur 8, décalé de 2   |
//! | `a!3` `a !`  | duplique le pas                                 |
//! | `a@2`        | le pas dure 2 fois plus longtemps               |
//! | `a _ _`      | prolonge le pas précédent                       |
//! | `a b . c d e`| groupes : équivaut à `[a b] [c d e]`            |
//! | `{a b c}%4`  | polymétrie : 3 éléments sur une grille de 4     |
//! | `[a | b]`    | choisit au hasard à chaque cycle                |
//! | `0..7`       | plage de nombres                                |

use crate::dsp::hash01;

#[derive(Clone, Debug)]
pub enum Node<T> {
    Rest,
    Leaf(T),
    /// Pas et leur poids relatif.
    Seq(Vec<(Node<T>, f64)>),
    Stack(Vec<Node<T>>),
    Alt(Vec<Node<T>>),
    Fast(Box<Node<T>>, u32),
    Slow(Box<Node<T>>, u32),
    Degrade(Box<Node<T>>, f32, u64),
    Euclid(Box<Node<T>>, Vec<bool>),
    Rev(Box<Node<T>>),
    /// Polymétrie : les éléments défilent sur une grille de N pas par cycle.
    Poly(Vec<Node<T>>, u32),
    /// Un élément tiré au hasard à chaque cycle.
    Choose(Vec<Node<T>>, u64),
    /// Vitesse fractionnaire (`a*1.5`, `a/1.5`) : le motif passe `f` fois par cycle.
    FastF(Box<Node<T>>, f64),
    /// Chaque coup est rejoué N fois dans sa propre durée (`ply 2`).
    Ply(Box<Node<T>>, u32),
    /// Le motif décalé d'une fraction de cycle, entre -1 et 1 (ce qui dépasse revient de la mesure voisine).
    Shift(Box<Node<T>>, f64),
}

/// Accélère (`f` > 1) ou ralentit un motif : un facteur entier garde les nœuds exacts.
pub fn speed<T>(n: Node<T>, f: f64) -> Node<T> {
    let whole = |x: f64| (x - x.round()).abs() < 1e-9 && x.round() >= 1.0;
    if whole(f) {
        if f.round() == 1.0 { n } else { Node::Fast(Box::new(n), f.round() as u32) }
    } else if whole(1.0 / f) {
        Node::Slow(Box::new(n), (1.0 / f).round() as u32)
    } else {
        Node::FastF(Box::new(n), f)
    }
}

impl<U> Node<Node<U>> {
    /// Remplace chaque feuille par le sous-arbre qu'elle contient.
    fn flatten_leaves(self) -> Node<U> {
        let many = |v: Vec<Node<Node<U>>>| v.into_iter().map(Node::flatten_leaves).collect::<Vec<_>>();
        match self {
            Node::Rest => Node::Rest,
            Node::Leaf(n) => n,
            Node::Seq(steps) => Node::Seq(steps.into_iter().map(|(n, w)| (n.flatten_leaves(), w)).collect()),
            Node::Stack(v) => Node::Stack(many(v)),
            Node::Alt(v) => Node::Alt(many(v)),
            Node::Poly(v, k) => Node::Poly(many(v), k),
            Node::Choose(v, s) => Node::Choose(many(v), s),
            Node::Fast(n, k) => Node::Fast(Box::new(n.flatten_leaves()), k),
            Node::Slow(n, k) => Node::Slow(Box::new(n.flatten_leaves()), k),
            Node::Degrade(n, p, s) => Node::Degrade(Box::new(n.flatten_leaves()), p, s),
            Node::Euclid(n, h) => Node::Euclid(Box::new(n.flatten_leaves()), h),
            Node::Rev(n) => Node::Rev(Box::new(n.flatten_leaves())),
            Node::FastF(n, f) => Node::FastF(Box::new(n.flatten_leaves()), f),
            Node::Ply(n, k) => Node::Ply(Box::new(n.flatten_leaves()), k),
            Node::Shift(n, d) => Node::Shift(Box::new(n.flatten_leaves()), d),
        }
    }
}

/// Un évènement : début et durée en fraction de cycle.
#[derive(Clone, Copy, Debug)]
pub struct Event<T> {
    pub t: f64,
    pub dur: f64,
    pub v: T,
}

impl<T: Copy> Node<T> {
    /// Ajoute dans `out` les évènements du cycle logique `cyc`, projetés dans
    /// la fenêtre [t0, t0 + span). N'alloue pas si `out` a assez de capacité.
    pub fn query(&self, cyc: i64, t0: f64, span: f64, out: &mut Vec<Event<T>>) {
        match self {
            Node::Rest => {}
            Node::Leaf(v) => out.push(Event { t: t0, dur: span, v: *v }),
            Node::Seq(steps) => {
                let total: f64 = steps.iter().map(|s| s.1).sum();
                let mut acc = 0.0;
                for (n, w) in steps {
                    n.query(cyc, t0 + span * acc / total, span * w / total, out);
                    acc += w;
                }
            }
            Node::Stack(layers) => {
                for l in layers {
                    l.query(cyc, t0, span, out);
                }
            }
            Node::Alt(ch) => {
                let n = ch.len() as i64;
                ch[cyc.rem_euclid(n) as usize].query(cyc.div_euclid(n), t0, span, out);
            }
            Node::Fast(ch, k) => {
                let k = *k as i64;
                let sub = span / k as f64;
                for i in 0..k {
                    ch.query(cyc * k + i, t0 + sub * i as f64, sub, out);
                }
            }
            Node::Slow(ch, k) => {
                let k = *k as i64;
                let start = out.len();
                let off = cyc.rem_euclid(k) as f64 * span;
                ch.query(cyc.div_euclid(k), t0 - off, span * k as f64, out);
                let end = t0 + span - 1e-9;
                retain_from(out, start, |e| e.t >= t0 - 1e-9 && e.t < end);
            }
            Node::Degrade(ch, p, seed) => {
                let start = out.len();
                ch.query(cyc, t0, span, out);
                retain_from(out, start, |e| rand01(cyc, e.t, *seed) >= *p);
            }
            Node::Euclid(ch, hits) => {
                let n = hits.len() as f64;
                for (j, &h) in hits.iter().enumerate() {
                    if h {
                        ch.query(cyc, t0 + span * j as f64 / n, span / n, out);
                    }
                }
            }
            Node::Poly(items, n) => {
                let (len, n) = (items.len() as i64, *n as i64);
                let sub = span / n as f64;
                for j in 0..n {
                    let g = cyc * n + j;
                    items[g.rem_euclid(len) as usize].query(g.div_euclid(len), t0 + sub * j as f64, sub, out);
                }
            }
            Node::Choose(items, seed) => {
                let i = ((rand01(cyc, t0, *seed) * items.len() as f32) as usize).min(items.len() - 1);
                items[i].query(cyc, t0, span, out);
            }
            Node::Rev(ch) => {
                let start = out.len();
                ch.query(cyc, t0, span, out);
                for e in &mut out[start..] {
                    e.t = 2.0 * t0 + span - e.t - e.dur;
                }
            }
            Node::FastF(ch, f) => {
                // Le cycle `cyc` couvre les cycles a … a + f du motif : on les pose tous, on garde ce qui tombe dedans.
                let start = out.len();
                let a = cyc as f64 * f;
                let sub = span / f;
                let (j0, j1) = ((a + 1e-9).floor() as i64, (a + f - 1e-9).ceil() as i64);
                for j in j0..j1 {
                    ch.query(j, t0 + (j as f64 - a) * sub, sub, out);
                }
                let end = t0 + span - 1e-9;
                retain_from(out, start, |e| e.t >= t0 - 1e-9 && e.t < end);
            }
            Node::Ply(ch, k) => {
                let start = out.len();
                ch.query(cyc, t0, span, out);
                let (m, k) = (out.len() - start, *k as usize);
                if k > 1 && m > 0 {
                    // Sur place, en partant de la fin : le coup i devient les coups i·k … i·k + k − 1.
                    let last = out[out.len() - 1];
                    out.resize(start + m * k, last);
                    for i in (0..m).rev() {
                        let e = out[start + i];
                        let d = e.dur / k as f64;
                        for j in 0..k {
                            out[start + i * k + j] = Event { t: e.t + d * j as f64, dur: d, v: e.v };
                        }
                    }
                }
            }
            Node::Shift(ch, d) => {
                let start = out.len();
                let off = d * span;
                ch.query(cyc, t0 + off, span, out);
                // Ce qui sort d'un côté de la mesure vient de la mesure voisine, de l'autre côté.
                if *d > 0.0 {
                    ch.query(cyc - 1, t0 + off - span, span, out);
                } else if *d < 0.0 {
                    ch.query(cyc + 1, t0 + off + span, span, out);
                }
                let end = t0 + span - 1e-9;
                retain_from(out, start, |e| e.t >= t0 - 1e-9 && e.t < end);
            }
        }
    }
}

/// Travail maximal d'un motif par mesure (coups et pas parcourus) : au-delà, le motif est
/// refusé à la lecture du fichier. Le moteur évalue les motifs sur le fil audio, à chaque
/// mesure, dans des tampons préalloués : un motif sans limite (`~*1000000000`) le figerait.
pub const MAX_COST: f64 = 2048.0;

impl<T> Node<T> {
    /// Borne haute du travail de `query` sur une mesure : feuilles et silences parcourus,
    /// répétitions comprises (`[hh*16]*4` coûte 64).
    pub fn cost(&self) -> f64 {
        match self {
            Node::Rest | Node::Leaf(_) => 1.0,
            Node::Seq(steps) => steps.iter().map(|(n, _)| n.cost()).sum(),
            Node::Stack(v) => v.iter().map(Node::cost).sum(),
            Node::Alt(v) | Node::Choose(v, _) => v.iter().map(Node::cost).fold(0.0, f64::max),
            Node::Fast(n, k) => n.cost() * *k as f64,
            Node::Slow(n, _) | Node::Degrade(n, _, _) | Node::Rev(n) => n.cost(),
            Node::Euclid(n, hits) => hits.len() as f64 + n.cost() * hits.iter().filter(|h| **h).count() as f64,
            Node::Poly(v, k) => v.iter().map(Node::cost).fold(0.0, f64::max) * *k as f64,
            Node::FastF(n, f) => n.cost() * (f.ceil() + 1.0),
            Node::Ply(n, k) => n.cost() * *k as f64,
            Node::Shift(n, _) => n.cost() * 2.0,
        }
    }

    /// Transforme chaque feuille (ex. mot → son), en s'arrêtant à la première erreur.
    /// Comme `try_map`, mais une feuille peut devenir plusieurs valeurs jouées
    /// ensemble (un accord nommé, `c3'min7`).
    pub fn try_map_multi<U, E>(&self, f: &mut dyn FnMut(&T) -> Result<Vec<U>, E>) -> Result<Node<U>, E> {
        let mut err = None;
        let mut leaf = |v: &T| -> Result<Node<U>, ()> {
            match f(v) {
                Ok(mut vs) if vs.len() == 1 => Ok(Node::Leaf(vs.pop().unwrap())),
                Ok(vs) => Ok(Node::Stack(vs.into_iter().map(Node::Leaf).collect())),
                Err(e) => {
                    err = Some(e);
                    Err(())
                }
            }
        };
        match self.try_map(&mut leaf) {
            Ok(n) => Ok(n.flatten_leaves()),
            Err(()) => Err(err.unwrap()),
        }
    }

    pub fn try_map<U, E>(&self, f: &mut dyn FnMut(&T) -> Result<U, E>) -> Result<Node<U>, E> {
        let boxed = |n: &Node<T>, f: &mut dyn FnMut(&T) -> Result<U, E>| n.try_map(f).map(Box::new);
        Ok(match self {
            Node::Rest => Node::Rest,
            Node::Leaf(v) => Node::Leaf(f(v)?),
            Node::Seq(steps) => {
                let mut out = Vec::with_capacity(steps.len());
                for (n, w) in steps {
                    out.push((n.try_map(f)?, *w));
                }
                Node::Seq(out)
            }
            Node::Stack(v) | Node::Alt(v) | Node::Poly(v, _) | Node::Choose(v, _) => {
                let mut out = Vec::with_capacity(v.len());
                for n in v {
                    out.push(n.try_map(f)?);
                }
                match self {
                    Node::Stack(_) => Node::Stack(out),
                    Node::Alt(_) => Node::Alt(out),
                    Node::Poly(_, k) => Node::Poly(out, *k),
                    Node::Choose(_, s) => Node::Choose(out, *s),
                    _ => unreachable!(),
                }
            }
            Node::Fast(n, k) => Node::Fast(boxed(n, f)?, *k),
            Node::Slow(n, k) => Node::Slow(boxed(n, f)?, *k),
            Node::Degrade(n, p, s) => Node::Degrade(boxed(n, f)?, *p, *s),
            Node::Euclid(n, h) => Node::Euclid(boxed(n, f)?, h.clone()),
            Node::Rev(n) => Node::Rev(boxed(n, f)?),
            Node::FastF(n, k) => Node::FastF(boxed(n, f)?, *k),
            Node::Ply(n, k) => Node::Ply(boxed(n, f)?, *k),
            Node::Shift(n, d) => Node::Shift(boxed(n, f)?, *d),
        })
    }
}

fn retain_from<T: Copy>(out: &mut Vec<Event<T>>, start: usize, keep: impl Fn(&Event<T>) -> bool) {
    let mut w = start;
    for r in start..out.len() {
        if keep(&out[r]) {
            out[w] = out[r];
            w += 1;
        }
    }
    out.truncate(w);
}

/// Aléatoire reproductible : même cycle + même position → même tirage.
fn rand01(cyc: i64, t: f64, seed: u64) -> f32 {
    let k = (cyc as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ ((t * 1e6).round() as i64 as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F)
        ^ seed.wrapping_mul(0x1656_67B1_9E37_79F9);
    hash01(k)
}

/// Algorithme de Bjorklund : répartit `k` coups le plus régulièrement possible sur `n` pas.
pub fn bjorklund(k: usize, n: usize) -> Vec<bool> {
    if k == 0 {
        return vec![false; n];
    }
    if k >= n {
        return vec![true; n];
    }
    let mut a: Vec<Vec<bool>> = vec![vec![true]; k];
    let mut b: Vec<Vec<bool>> = vec![vec![false]; n - k];
    while b.len() > 1 {
        let m = a.len().min(b.len());
        let mut na = Vec::with_capacity(m);
        for i in 0..m {
            let mut x = a[i].clone();
            x.extend_from_slice(&b[i]);
            na.push(x);
        }
        let rest = if a.len() > m { a[m..].to_vec() } else { b[m..].to_vec() };
        a = na;
        b = rest;
    }
    a.into_iter().chain(b).flatten().collect()
}

#[derive(Debug)]
pub struct PatError {
    pub col: usize,
    pub msg: String,
}

pub fn parse(src: &str) -> Result<Node<String>, PatError> {
    let mut p = Parser { s: src.chars().collect(), i: 0, seed: 0 };
    p.stack(None)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '#' | '.' | '-' | ':' | '_' | '\'')
}

struct Parser {
    s: Vec<char>,
    i: usize,
    seed: u64,
}

type Steps = Vec<(Node<String>, f64)>;

impl Parser {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn ws(&mut self) {
        while matches!(self.peek(), Some(c) if c.is_whitespace()) {
            self.i += 1;
        }
    }

    fn err<T>(&self, msg: impl Into<String>) -> Result<T, PatError> {
        Err(PatError { col: self.i + 1, msg: msg.into() })
    }

    fn expect(&mut self, c: char) -> Result<(), PatError> {
        self.ws();
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            self.err(format!("'{c}' attendu"))
        }
    }

    fn int(&mut self) -> Result<u32, PatError> {
        self.ws();
        let st = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
            self.i += 1;
        }
        if st == self.i {
            return self.err("nombre entier attendu");
        }
        let txt: String = self.s[st..self.i].iter().collect();
        txt.parse().or_else(|_| self.err("nombre trop grand"))
    }

    /// Le nombre après `*` ou `/` : entier (`*3`) ou à virgule (`*1.5`).
    fn factor(&mut self, op: char) -> Result<f64, PatError> {
        self.ws();
        let st = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit() || (c == '.' && matches!(self.s.get(self.i + 1), Some(d) if d.is_ascii_digit()))) {
            self.i += 1;
        }
        if st == self.i {
            return self.err(format!("nombre attendu après '{op}' (ex. {op}3 ou {op}1.5)"));
        }
        let txt: String = self.s[st..self.i].iter().collect();
        let Ok(f) = txt.parse::<f64>() else { return self.err(format!("nombre illisible après '{op}'")) };
        if f <= 0.0 {
            return self.err(format!("{op}0 n'a pas de sens"));
        }
        if f.fract() != 0.0 && !(0.01..=256.0).contains(&f) {
            return self.err(format!("facteur à virgule après '{op}' : entre 0.01 et 256"));
        }
        if f > u32::MAX as f64 {
            return self.err("nombre trop grand");
        }
        Ok(f)
    }

    fn num(&mut self) -> Result<f64, PatError> {
        self.ws();
        let st = self.i;
        while matches!(self.peek(), Some(c) if c.is_ascii_digit() || c == '.') {
            self.i += 1;
        }
        let txt: String = self.s[st..self.i].iter().collect();
        txt.parse().or_else(|_| self.err("nombre attendu"))
    }

    /// Séquences séparées par des virgules, jusqu'à `close` (consommé) ou la fin.
    /// Séquences séparées par `,` (superposées) ou `|` (choix aléatoire), jusqu'à `close`.
    fn stack(&mut self, close: Option<char>) -> Result<Node<String>, PatError> {
        let mut layers = vec![seq_node(self.steps(close)?)];
        let sep = self.peek().filter(|c| *c == ',' || *c == '|');
        while let Some(c) = self.peek().filter(|c| *c == ',' || *c == '|') {
            if Some(c) != sep {
                return self.err("on ne mélange pas ',' et '|' au même niveau : ajoute des [ ]");
            }
            self.i += 1;
            layers.push(seq_node(self.steps(close)?));
        }
        if let Some(c) = close {
            self.expect(c)?;
        }
        Ok(match (layers.len(), sep) {
            (1, _) => layers.pop().unwrap(),
            (_, Some('|')) => {
                self.seed += 1;
                Node::Choose(layers, 0xC405E + self.seed)
            }
            _ => Node::Stack(layers),
        })
    }

    fn standalone(&self, c: char) -> bool {
        self.peek() == Some(c) && !matches!(self.s.get(self.i + 1), Some(&n) if is_word(n))
    }

    fn steps(&mut self, close: Option<char>) -> Result<Steps, PatError> {
        let mut out: Steps = Vec::new();
        let mut groups: Vec<Steps> = Vec::new();
        loop {
            self.ws();
            let Some(c) = self.peek() else {
                if let Some(cl) = close {
                    return self.err(format!("'{cl}' fermant manquant"));
                }
                break;
            };
            if Some(c) == close || c == ',' || c == '|' {
                break;
            }
            if c == ']' || c == '>' || c == '}' {
                return self.err(format!("'{c}' sans ouverture correspondante"));
            }
            if self.standalone('_') {
                self.i += 1;
                match out.last_mut() {
                    Some(last) => last.1 += 1.0,
                    None => return self.err("'_' doit suivre un pas"),
                }
                continue;
            }
            if self.standalone('.') {
                self.i += 1;
                if out.is_empty() {
                    return self.err("'.' sépare deux groupes de pas : rien avant");
                }
                groups.push(std::mem::take(&mut out));
                continue;
            }
            if c == '!' {
                self.i += 1;
                match out.last().cloned() {
                    Some(s) => out.push(s),
                    None => return self.err("'!' doit suivre un pas"),
                }
                continue;
            }
            let (node, w, reps) = self.step()?;
            for _ in 0..reps {
                out.push((node.clone(), w));
            }
        }
        if !groups.is_empty() {
            if out.is_empty() {
                return self.err("'.' sépare deux groupes de pas : rien après");
            }
            groups.push(out);
            return Ok(groups.into_iter().map(|g| (seq_node(g), 1.0)).collect());
        }
        Ok(out)
    }

    fn step(&mut self) -> Result<(Node<String>, f64, usize), PatError> {
        let mut node = match self.peek().unwrap() {
            '~' => {
                self.i += 1;
                Node::Rest
            }
            '[' => {
                self.i += 1;
                self.stack(Some(']'))?
            }
            '<' => {
                self.i += 1;
                let st = self.steps(Some('>'))?;
                if self.peek() == Some(',') {
                    return self.err("pas de ',' dans < > (mets les accords entre [ ])");
                }
                self.i += 1;
                if st.is_empty() { Node::Rest } else { Node::Alt(st.into_iter().map(|s| s.0).collect()) }
            }
            '{' => {
                self.i += 1;
                let mut layers: Vec<Vec<Node<String>>> = Vec::new();
                loop {
                    let st = self.steps(Some('}'))?;
                    if st.is_empty() {
                        return self.err("{ } vide");
                    }
                    layers.push(st.into_iter().map(|s| s.0).collect());
                    if self.peek() == Some(',') {
                        self.i += 1;
                    } else {
                        break;
                    }
                }
                self.expect('}')?;
                // Sans %N, la grille est celle de la première couche.
                let n = if self.peek() == Some('%') {
                    self.i += 1;
                    self.int()?.max(1)
                } else {
                    layers[0].len() as u32
                };
                let mut polys: Vec<Node<String>> = layers.into_iter().map(|l| Node::Poly(l, n)).collect();
                if polys.len() == 1 { polys.pop().unwrap() } else { Node::Stack(polys) }
            }
            c if is_word(c) => {
                let st = self.i;
                while matches!(self.peek(), Some(c) if is_word(c)) {
                    self.i += 1;
                }
                let word: String = self.s[st..self.i].iter().collect();
                match word.split_once("..").map(|(a, b)| (a.parse::<i64>(), b.parse::<i64>())) {
                    Some((Ok(a), Ok(b))) => {
                        if (a - b).abs() > 255 {
                            return self.err("plage trop longue (256 valeurs maximum)");
                        }
                        let vals: Vec<i64> = if a <= b { (a..=b).collect() } else { (b..=a).rev().collect() };
                        Node::Seq(vals.into_iter().map(|v| (Node::Leaf(v.to_string()), 1.0)).collect())
                    }
                    _ => Node::Leaf(word),
                }
            }
            c => return self.err(format!("caractère inattendu '{c}'")),
        };
        let (mut w, mut reps) = (1.0, 1usize);
        loop {
            match self.peek() {
                Some(c @ ('*' | '/')) => {
                    self.i += 1;
                    let f = self.factor(c)?;
                    node = speed(node, if c == '*' { f } else { 1.0 / f });
                }
                Some('?') => {
                    self.i += 1;
                    let p = if matches!(self.peek(), Some(c) if c.is_ascii_digit() || c == '.') {
                        self.num()? as f32
                    } else {
                        0.5
                    };
                    self.seed += 1;
                    node = Node::Degrade(Box::new(node), p.clamp(0.0, 1.0), self.seed);
                }
                Some('(') => {
                    self.i += 1;
                    let k = self.int()? as usize;
                    self.expect(',')?;
                    let n = self.int()? as usize;
                    self.ws();
                    let r = if self.peek() == Some(',') {
                        self.i += 1;
                        self.int()? as usize
                    } else {
                        0
                    };
                    self.expect(')')?;
                    if n == 0 || n > 256 {
                        return self.err("le nombre de pas euclidiens doit être entre 1 et 256");
                    }
                    let mut hits = bjorklund(k.min(n), n);
                    hits.rotate_left(r % n);
                    node = Node::Euclid(Box::new(node), hits);
                }
                Some('!') => {
                    self.i += 1;
                    if matches!(self.peek(), Some(c) if c.is_ascii_digit()) {
                        reps = (self.int()? as usize).max(1);
                    } else {
                        reps += 1;
                    }
                }
                Some('@') => {
                    self.i += 1;
                    w = self.num()?;
                    if w <= 0.0 {
                        return self.err("le poids après @ doit être positif");
                    }
                }
                _ => break,
            }
        }
        Ok((node, w, reps))
    }
}

fn seq_node(steps: Steps) -> Node<String> {
    match steps.len() {
        0 => Node::Rest,
        1 => steps.into_iter().next().unwrap().0,
        _ => Node::Seq(steps),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(src: &str, cyc: i64) -> Vec<(f64, String)> {
        let node = parse(src).unwrap();
        let idx: Vec<String> = {
            let mut v = Vec::new();
            node.try_map::<(), ()>(&mut |w: &String| {
                v.push(w.clone());
                Ok(())
            })
            .unwrap();
            v
        };
        let mut n = 0usize;
        let mapped = node
            .try_map::<usize, ()>(&mut |_| {
                n += 1;
                Ok(n - 1)
            })
            .unwrap();
        let mut out = Vec::new();
        mapped.query(cyc, 0.0, 1.0, &mut out);
        out.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap());
        out.iter().map(|e| ((e.t * 1000.0).round() / 1000.0, idx[e.v].clone())).collect()
    }

    #[test]
    fn sequence_et_groupes() {
        assert_eq!(
            events("bd [hh hh] sn", 0),
            vec![(0.0, "bd".into()), (0.333, "hh".into()), (0.5, "hh".into()), (0.667, "sn".into())]
        );
    }

    #[test]
    fn alternance() {
        assert_eq!(events("<a b>", 0), vec![(0.0, "a".into())]);
        assert_eq!(events("<a b>", 1), vec![(0.0, "b".into())]);
        assert_eq!(events("<a b>*2", 0), vec![(0.0, "a".into()), (0.5, "b".into())]);
    }

    #[test]
    fn alternance_repetee_sans_avancer() {
        // `*2` fait défiler l'alternance dans la mesure ; `!2` la répète sans la faire avancer.
        assert_eq!(events("<a b>!2", 0), vec![(0.0, "a".into()), (0.5, "a".into())]);
        assert_eq!(events("<a b>!2", 1), vec![(0.0, "b".into()), (0.5, "b".into())]);
        // `!` dans une alternance : la même valeur plusieurs mesures de suite.
        let bars: Vec<String> = (0..4).map(|c| events("<a!2 b>", c)[0].1.clone()).collect();
        assert_eq!(bars, ["a", "a", "b", "a"]);
        // Une alternance dans une alternance avance moins vite : elle ne joue qu'une mesure sur deux.
        let bars: Vec<String> = (0..4).map(|c| events("<<a b> c>", c)[0].1.clone()).collect();
        assert_eq!(bars, ["a", "c", "b", "c"]);
    }

    #[test]
    fn vitesse_fractionnaire() {
        // `*1.5` : trois passages du motif en deux mesures.
        assert_eq!(events("[a b]*1.5", 0), vec![(0.0, "a".into()), (0.333, "b".into()), (0.667, "a".into())]);
        assert_eq!(events("[a b]*1.5", 1), vec![(0.0, "b".into()), (0.333, "a".into()), (0.667, "b".into())]);
        assert_eq!(events("[a b]*1.5", 2), events("[a b]*1.5", 0), "le tout se répète toutes les deux mesures");
        // `/1.5` : deux passages en trois mesures.
        let bars: Vec<Vec<(f64, String)>> = (0..3).map(|c| events("[a b]/1.5", c)).collect();
        assert_eq!(bars[0], vec![(0.0, "a".into()), (0.75, "b".into())]);
        assert_eq!(bars[1], vec![(0.5, "a".into())]);
        assert_eq!(bars[2], vec![(0.25, "b".into())]);
        // Un facteur entier écrit avec une virgule reste exact, et les entiers ne changent pas.
        assert_eq!(events("a*2.0", 0), events("a*2", 0));
        assert_eq!(events("[a b]/0.5", 0), events("[a b]*2", 0));
        assert_eq!(events("<a b>*2", 5), vec![(0.0, "a".into()), (0.5, "b".into())]);
        // Mesures négatives et lointaines : jamais de coup hors de la mesure, jamais de doublon.
        for c in [-7i64, -1, 0, 1, 9999, 100_003] {
            let e = events("[a b c]*1.3", c);
            assert!(e.iter().all(|(t, _)| (0.0..1.0).contains(t)), "{c} : {e:?}");
            assert!(e.windows(2).all(|w| w[1].0 - w[0].0 > 0.2), "{c} : {e:?}");
            assert!((3..=4).contains(&e.len()), "{c} : {e:?}");
        }
        assert!(parse("a*").is_err() && parse("a*0").is_err() && parse("a/0.0").is_err() && parse("a*0.001").is_err());
        // Un point isolé reste le séparateur de groupes.
        assert_eq!(events("a*2 . b", 0), vec![(0.0, "a".into()), (0.25, "a".into()), (0.5, "b".into())]);
    }

    #[test]
    fn repetition_et_decalage() {
        let q = |n: &Node<usize>, c: i64| {
            let mut out = Vec::new();
            n.query(c, 0.0, 1.0, &mut out);
            out.sort_by(|a, b| a.t.total_cmp(&b.t));
            out.iter().map(|e| ((e.t * 1000.0).round() / 1000.0, (e.dur * 1000.0).round() / 1000.0, e.v)).collect::<Vec<_>>()
        };
        let seq = |v: &[usize]| Node::Seq(v.iter().map(|x| (Node::Leaf(*x), 1.0)).collect());
        // Ply : chaque coup rejoué dans sa propre durée.
        let ply = Node::Ply(Box::new(seq(&[1, 2])), 3);
        assert_eq!(q(&ply, 0), vec![(0.0, 0.167, 1), (0.167, 0.167, 1), (0.333, 0.167, 1), (0.5, 0.167, 2), (0.667, 0.167, 2), (0.833, 0.167, 2)]);
        assert_eq!(ply.cost(), 6.0);
        assert_eq!(q(&Node::Ply(Box::new(Node::<usize>::Rest), 4), 0), vec![]);
        // Décalage : ce qui sort par la fin de la mesure revient au début de la suivante.
        let alt = Node::Alt(vec![seq(&[1, 2]), seq(&[3, 4])]);
        let late = Node::Shift(Box::new(alt.clone()), 0.25);
        assert_eq!(q(&late, 1), vec![(0.25, 0.5, 3), (0.75, 0.5, 4)]);
        let late = Node::Shift(Box::new(alt.clone()), 0.75);
        assert_eq!(q(&late, 1), vec![(0.25, 0.5, 2), (0.75, 0.5, 3)], "le 2 de la mesure d'avant, puis le 3 de celle-ci");
        // En avance : ce qui manque vient de la mesure d'après.
        let early = Node::Shift(Box::new(alt), -0.25);
        assert_eq!(q(&early, 0), vec![(0.25, 0.5, 2), (0.75, 0.5, 3)]);
        assert_eq!(early.cost(), 4.0);
    }

    #[test]
    fn euclidien() {
        assert_eq!(bjorklund(3, 8), vec![true, false, false, true, false, false, true, false]);
        assert_eq!(bjorklund(5, 8), vec![true, false, true, true, false, true, true, false]);
        assert_eq!(events("bd(3,8)", 0).len(), 3);
    }

    #[test]
    fn lent() {
        assert_eq!(events("[a b]/2", 0), vec![(0.0, "a".into())]);
        assert_eq!(events("[a b]/2", 1), vec![(0.0, "b".into())]);
    }

    #[test]
    fn repetitions_et_poids() {
        assert_eq!(events("a!3", 0).len(), 3);
        assert_eq!(events("a ! b", 0).len(), 3);
        assert_eq!(events("a@3 b", 0), vec![(0.0, "a".into()), (0.75, "b".into())]);
    }

    #[test]
    fn prolongation_et_groupes() {
        assert_eq!(events("a _ _ b", 0), vec![(0.0, "a".into()), (0.75, "b".into())]);
        assert_eq!(
            events("a b . c c c", 0),
            vec![(0.0, "a".into()), (0.25, "b".into()), (0.5, "c".into()), (0.667, "c".into()), (0.833, "c".into())]
        );
        // `_` dans un nom de sample reste un nom.
        assert_eq!(events("my_kick", 0), vec![(0.0, "my_kick".into())]);
    }

    #[test]
    fn polymetrie() {
        let names = |c| events("{a b c}%4", c).into_iter().map(|e| e.1).collect::<Vec<_>>().join("");
        assert_eq!(names(0), "abca");
        assert_eq!(names(1), "bcab");
        let two = events("{a b c, d e}", 0).into_iter().map(|e| e.1).collect::<Vec<_>>().join("");
        assert_eq!(two.chars().filter(|c| "de".contains(*c)).collect::<String>(), "ded");
    }

    #[test]
    fn choix_aleatoire_reproductible() {
        let picks: Vec<String> = (0..40).map(|c| events("[a | b | c]", c)[0].1.clone()).collect();
        assert!(["a", "b", "c"].iter().all(|x| picks.iter().any(|p| p == x)), "les 3 doivent sortir");
        assert_eq!(events("[a | b | c]", 7), events("[a | b | c]", 7));
        assert!(parse("[a | b, c]").is_err());
    }

    #[test]
    fn plages() {
        assert_eq!(events("0..3", 0).len(), 4);
        assert_eq!(events("3..0", 0)[0].1, "3");
    }

    #[test]
    fn erreurs() {
        assert!(parse("[bd sn").is_err());
        assert!(parse("bd ]").is_err());
        assert!(parse("bd*").is_err());
    }
}

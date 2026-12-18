//! Compteur d'allocations par fil d'exécution.
//!
//! Le fil audio ne doit ni allouer ni libérer de mémoire : l'allocateur du système peut prendre un
//! verrou, et faire attendre le son. Ce module rend la règle *mesurable* : chaque fil compte ses
//! appels à l'allocateur (trois additions dans une variable locale au fil, rien de partagé). Le
//! test d'endurance (`platine endurance`) et les tests du moteur lisent ces compteurs autour du
//! calcul des blocs.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

/// L'allocateur du système, avec un compteur par fil.
pub struct Compteur;

thread_local! {
    static ALLOCS: Cell<u64> = const { Cell::new(0) };
    static FREES: Cell<u64> = const { Cell::new(0) };
    static LIVE: Cell<i64> = const { Cell::new(0) };
}

/// Ce qu'un fil a demandé à l'allocateur depuis son démarrage.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Compte {
    /// Allocations (et agrandissements).
    pub allocs: u64,
    /// Libérations.
    pub frees: u64,
    /// Octets alloués moins octets libérés par ce fil (négatif s'il libère ce qu'un autre a alloué).
    pub live: i64,
}

impl Compte {
    /// Appels à l'allocateur entre `before` et `self`.
    pub fn calls_since(&self, before: &Compte) -> u64 {
        (self.allocs - before.allocs) + (self.frees - before.frees)
    }
}

/// Les compteurs du fil appelant.
pub fn compte() -> Compte {
    Compte { allocs: ALLOCS.try_with(Cell::get).unwrap_or(0), frees: FREES.try_with(Cell::get).unwrap_or(0), live: LIVE.try_with(Cell::get).unwrap_or(0) }
}

// `try_with` : pendant l'arrêt d'un fil, ses variables locales n'existent plus ; on ne compte plus.
fn note_alloc(bytes: usize) {
    let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
    let _ = LIVE.try_with(|c| c.set(c.get() + bytes as i64));
}

fn note_free(bytes: usize) {
    let _ = FREES.try_with(|c| c.set(c.get() + 1));
    let _ = LIVE.try_with(|c| c.set(c.get() - bytes as i64));
}

// SAFETY : tout est délégué à `System` ; les compteurs ne touchent pas à la mémoire rendue.
unsafe impl GlobalAlloc for Compteur {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            note_alloc(layout.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            note_alloc(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        note_free(layout.size());
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            // Un agrandissement compte comme une allocation : c'est un appel qui peut attendre.
            let _ = ALLOCS.try_with(|c| c.set(c.get() + 1));
            let _ = LIVE.try_with(|c| c.set(c.get() + new_size as i64 - layout.size() as i64));
        }
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compte_les_appels_du_fil() {
        let a = compte();
        let v: Vec<u64> = Vec::with_capacity(1000);
        let b = compte();
        assert_eq!(b.allocs - a.allocs, 1);
        assert_eq!(b.live - a.live, 8000);
        drop(v);
        let c = compte();
        assert_eq!(c.frees - b.frees, 1);
        assert_eq!(c.live, a.live);
        assert_eq!(c.calls_since(&a), 2);
        // Un calcul sans allocation ne compte rien.
        let d = compte();
        let x: u64 = (0..1000u64).sum();
        std::hint::black_box(x);
        assert_eq!(compte().calls_since(&d), 0);
        // Un autre fil a ses propres compteurs : il y voit ses appels, et eux seuls.
        let other = std::thread::spawn(|| {
            let a = compte();
            drop(std::hint::black_box(vec![0u8; 4096]));
            (a, compte())
        })
        .join()
        .unwrap();
        assert_eq!(other.1.calls_since(&other.0), 2);
        assert!(other.0.allocs < c.allocs, "le fil neuf ne part pas des compteurs de celui-ci");
    }
}

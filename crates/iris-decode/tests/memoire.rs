//! Un en-tête mensonger ne fait pas réserver des Go. Seul dans son fichier : l'allocateur compte pour tout le processus.
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Watch;
static LARGEST: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Watch {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        LARGEST.fetch_max(l.size(), Ordering::Relaxed);
        System.alloc(l)
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        System.dealloc(p, l)
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        LARGEST.fetch_max(n, Ordering::Relaxed);
        System.realloc(p, l, n)
    }
}

#[global_allocator]
static WATCH: Watch = Watch;

/// Bug : `ffmpeg -f wav -` ne connaît pas la taille finale et écrit 0xFFFFFFFF ; decode réservait 2 x 4 Go.
#[test]
fn wav_ecrit_dans_un_tube() {
    let mut w = b"RIFF\xff\xff\xff\xffWAVEfmt \x10\0\0\0\x01\0\x02\0".to_vec();
    w.extend(44_100u32.to_le_bytes());
    w.extend((44_100u32 * 4).to_le_bytes());
    w.extend([4, 0, 16, 0]);
    w.extend(b"data\xff\xff\xff\xff");
    w.extend(std::iter::repeat_n([0u8, 32], 2 * 1000).flatten());
    let p = iris_decode::decode_bytes(w, Some("wav")).unwrap();
    assert_eq!((p.l.len(), p.r.len(), p.sr), (1000, 1000, 44_100.0));
    let mb = LARGEST.load(Ordering::Relaxed) / 1_000_000;
    assert!(mb < 32, "une allocation de {mb} Mo pour 4 Ko de son");
}

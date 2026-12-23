//! macOS: what the editor does with `mac::power` - awake and at full speed while it plays or records (each
//! job holds its own, `export::spawn_job`), and smaller frame caches while the Mac runs short of memory: the
//! picture memory of an Apple chip is the same memory.

use super::*;
use crate::mac::power;

/// The caches' share while memory is short (`power::memory_pressure`): all of it, half, then the least that plays.
/// `App::playback_want` asks for it, and `health_ctl` hands it to the players.
pub(super) fn share(budget: usize, pressure: u8) -> usize {
    match pressure {
        0 => budget,
        1 => budget / 2,
        _ => (budget / 8).max(128 << 20).min(budget),
    }
}

/// FRAME_HOOKS entry.
pub(super) fn tick(app: &mut App, ctx: &egui::Context) {
    let playing = app.player.is_playing() || app.source.as_ref().is_some_and(|s| s.player.is_playing());
    power::keep_media(playing || app.screen_rec.is_some() || app.voice_rec.is_some());

    static WATCH: std::sync::Once = std::sync::Once::new();
    WATCH.call_once(|| {
        let ctx = ctx.clone();
        power::watch_memory(move || ctx.request_repaint());
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_memory_shrinks_the_caches_and_never_grows_them() {
        let gb = 1usize << 30;
        assert_eq!([0, 1, 2].map(|p| share(2 * gb, p)), [2 * gb, gb, gb / 4]);
        assert_eq!(share(64 << 20, 2), 64 << 20, "a small budget the user set stays");
    }

    /// The hooks in the order the app runs them: the smaller budget is what the player ends the frame with, and the
    /// whole one comes back with the memory.
    #[test]
    fn a_player_keeps_the_smaller_cache_while_memory_is_short() {
        let (mut app, ctx) = (crate::ui::app::tests::test_app("short-memory"), egui::Context::default());
        app.settings.cache_mb = 2048;
        let mut at = |pressure: u8| {
            power::set_memory_pressure(pressure);
            let _ = ctx.run(egui::RawInput::default(), |ctx| {
                tick(&mut app, ctx);
                health_ctl::tick(&mut app, ctx);
            });
            app.player.applied().cache_bytes.unwrap() >> 20
        };
        let got = [0, 2, 1, 0].map(&mut at);
        power::set_memory_pressure(0);
        assert_eq!(got, [2048, 256, 1024, 2048]);
    }
}

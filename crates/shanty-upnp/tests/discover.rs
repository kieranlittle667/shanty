//! Looks for real players on the network this computer is on. It only searches and reads their
//! descriptions; nothing is played. Run it with `cargo test -p shanty-upnp --test discover --
//! --ignored --nocapture`.

use std::time::{Duration, Instant};

#[test]
#[ignore = "looks at the real network"]
fn lists_the_players_on_this_network() {
    let started = Instant::now();
    let players = shanty_upnp::discover(Duration::from_secs(4));
    println!("{} player(s) in {:.1?}", players.len(), started.elapsed());
    for player in &players {
        println!(
            "  {} at {}: {:?}, volume {:?}, {:?}",
            player.name,
            player.address,
            player.state(),
            player.volume(),
            player.position().map(|p| (p.position_ms, p.duration_ms))
        );
    }
}

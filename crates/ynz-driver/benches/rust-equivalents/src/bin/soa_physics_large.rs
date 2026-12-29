#[path = "../soa_players.rs"]
mod soa_players;

fn main() {
    soa_players::run_array_of_structs(1024, 16_384);
}

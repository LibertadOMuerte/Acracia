// Sin consola extra en Windows en las compilaciones de lanzamiento.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    reproductor_hifi_lib::run()
}

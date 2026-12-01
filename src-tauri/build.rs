fn main() {
    // Los iconos se incrustan en el .exe (icon.ico) y en el binario (icono de la ventana y de la barra de
    // tareas); tauri-build no vigila esa carpeta, así que al cambiarlos no se recompilaba y seguía el viejo.
    println!("cargo:rerun-if-changed=icons");
    tauri_build::build()
}

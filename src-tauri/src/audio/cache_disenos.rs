//! Diseños de filtros compartidos entre el motor, el analizador y la interfaz.
use std::sync::{Arc, Mutex};

/// Pocas claves por caché. La más reciente queda al final y la primera sale al llenarse.
pub(super) struct CacheDisenos<K, V> {
    maximo: usize,
    entradas: Mutex<Vec<(K, Arc<V>)>>,
}

impl<K: Eq, V> CacheDisenos<K, V> {
    pub const fn nueva(maximo: usize) -> Self {
        assert!(maximo > 0);
        Self {
            maximo,
            entradas: Mutex::new(Vec::new()),
        }
    }

    fn buscar(entradas: &mut Vec<(K, Arc<V>)>, clave: &K) -> Option<Arc<V>> {
        let i = entradas.iter().position(|(k, _)| k == clave)?;
        let entrada = entradas.remove(i);
        let valor = Arc::clone(&entrada.1);
        entradas.push(entrada);
        Some(valor)
    }

    pub fn obtener(&self, clave: K, crear: impl FnOnce() -> V) -> Arc<V> {
        {
            let mut entradas = self.entradas.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(valor) = Self::buscar(&mut entradas, &clave) {
                return valor;
            }
        }
        // Diseñar un FIR puede tardar cientos de milisegundos. No bloquear otros aciertos.
        let nuevo = Arc::new(crear());
        let mut entradas = self.entradas.lock().unwrap_or_else(|e| e.into_inner());
        // Otro hilo pudo terminar el mismo diseño mientras calculábamos.
        if let Some(valor) = Self::buscar(&mut entradas, &clave) {
            return valor;
        }
        let descartado = (entradas.len() == self.maximo).then(|| entradas.remove(0));
        entradas.push((clave, Arc::clone(&nuevo)));
        drop(entradas);
        drop(descartado);
        nuevo
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_expulsa_el_menos_reciente_y_respeta_el_filtro_en_uso() {
        let cache = CacheDisenos::nueva(2);
        let a = cache.obtener(1, || 10);
        let b = cache.obtener(2, || 20);
        assert!(Arc::ptr_eq(&a, &cache.obtener(1, || unreachable!())));
        cache.obtener(3, || 30);
        assert!(Arc::ptr_eq(&a, &cache.obtener(1, || unreachable!())));
        assert_eq!(*cache.obtener(2, || 21), 21);
        assert_eq!(*b, 20);
    }

    #[test]
    fn dos_calculos_concurrentes_comparten_el_resultado() {
        let cache = CacheDisenos::nueva(2);
        let barrera = std::sync::Barrier::new(2);
        let pedir = || {
            cache.obtener(1, || {
                barrera.wait();
                42
            })
        };
        std::thread::scope(|s| {
            let otro = s.spawn(pedir);
            let local = pedir();
            assert!(Arc::ptr_eq(&local, &otro.join().unwrap()));
        });
    }
}

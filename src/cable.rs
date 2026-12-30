//! Reconoce VB-CABLE entre los dispositivos.

/// Posición del cable estéreo en una lista de salidas o de micrófonos. El nombre visible cambia según el
/// Windows ("CABLE Input (VB-Audio Virtual Cable)" o "Altavoces (VB-Audio
/// Virtual Cable)"), así que se busca por el controlador. La variante de 16
/// canales solo se usa si no hay otra.
pub fn find<S: AsRef<str>>(names: &[S]) -> Option<usize> {
    names
        .iter()
        .enumerate()
        .map(|(i, name)| (i, name.as_ref().to_lowercase()))
        .filter(|(_, name)| name.contains("vb-audio virtual cable"))
        .min_by_key(|(_, name)| (name.contains("16"), !name.starts_with("cable input")))
        .map(|(i, _)| i)
}

#[cfg(test)]
mod tests {
    use super::find;

    #[test]
    fn finds_localized_name() {
        let names = [
            "Auriculares (Realtek(R) Audio)",
            "CABLE In 16 Ch (VB-Audio Virtual Cable)",
            "Altavoces (VB-Audio Virtual Cable)",
            "Altavoces (Realtek(R) Audio)",
        ];
        assert_eq!(find(&names), Some(2));
    }

    #[test]
    fn finds_english_name() {
        let names = ["Speakers (Realtek)", "CABLE Input (VB-Audio Virtual Cable)"];
        assert_eq!(find(&names), Some(1));
    }

    #[test]
    fn finds_the_microphone_side() {
        let names = [
            "Micrófono (Realtek(R) Audio)",
            "CABLE Out 16 Ch (VB-Audio Virtual Cable)",
            "CABLE Output (VB-Audio Virtual Cable)",
        ];
        assert_eq!(find(&names), Some(2));
    }

    #[test]
    fn ignores_other_devices() {
        assert_eq!(find(&["Altavoces (Realtek(R) Audio)"]), None);
    }
}

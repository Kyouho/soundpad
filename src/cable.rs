//! Reconoce VB-CABLE entre los dispositivos de salida.

/// Posición de la entrada estéreo del cable. El nombre visible cambia según el
/// Windows ("CABLE Input (VB-Audio Virtual Cable)" o "Altavoces (VB-Audio
/// Virtual Cable)"), así que se busca por el controlador. La variante de 16
/// canales solo se usa si no hay otra.
pub fn find_input<S: AsRef<str>>(names: &[S]) -> Option<usize> {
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
    use super::find_input;

    #[test]
    fn finds_localized_name() {
        let names = [
            "Auriculares (Realtek(R) Audio)",
            "CABLE In 16 Ch (VB-Audio Virtual Cable)",
            "Altavoces (VB-Audio Virtual Cable)",
            "Altavoces (Realtek(R) Audio)",
        ];
        assert_eq!(find_input(&names), Some(2));
    }

    #[test]
    fn finds_english_name() {
        let names = ["Speakers (Realtek)", "CABLE Input (VB-Audio Virtual Cable)"];
        assert_eq!(find_input(&names), Some(1));
    }

    #[test]
    fn ignores_other_devices() {
        assert_eq!(find_input(&["Altavoces (Realtek(R) Audio)"]), None);
    }
}

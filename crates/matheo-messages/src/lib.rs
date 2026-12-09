//! Les textes envoyés sur Telegram ne sont pas écrits dans le code : chaque crate
//! a un fichier `messages.toml` à sa racine, qu'on peut modifier sans toucher au Rust.
//!
//! Dans ces fichiers, `{nom}` est remplacé par une valeur au moment de l'envoi.
//! Exemple : `"Nouvelle issue sur {repo}"` devient `"Nouvelle issue sur moi/projet"`.
//!
//! Le fichier est inclus dans le programme à la compilation (`include_str!`) :
//! après une modification, il suffit de recompiler (ou `docker compose up -d --build`).
//!
//! Utilisation dans une crate :
//! ```ignore
//! static MESSAGES: LazyLock<Messages> =
//!     LazyLock::new(|| matheo_messages::load("matheo-github", include_str!("../messages.toml")));
//! ```

use std::fmt::Display;

use serde::de::DeserializeOwned;

/// Lit un `messages.toml` et le range dans la structure `T` de la crate.
///
/// S'arrête avec un message clair si le fichier est mal écrit ou s'il manque un texte :
/// mieux vaut que le bot refuse de démarrer plutôt qu'envoyer des messages cassés.
pub fn load<T: DeserializeOwned>(crate_name: &str, toml_text: &str) -> T {
    // Sous Windows, Git peut transformer les fins de ligne en "\r\n" : on les remet en "\n".
    let toml_text = toml_text.replace("\r\n", "\n");
    match toml::from_str(&toml_text) {
        Ok(messages) => messages,
        Err(error) => panic!("crates/{crate_name}/messages.toml est invalide :\n{error}"),
    }
}

/// Remplace chaque `{nom}` du modèle par sa valeur.
///
/// `fill("Bonjour {nom} !", &[("nom", &"Mathéo")])` donne `"Bonjour Mathéo !"`.
pub fn fill(template: &str, values: &[(&str, &dyn Display)]) -> String {
    values.iter().fold(template.to_string(), |text, (name, value)| {
        text.replace(&format!("{{{name}}}"), &value.to_string())
    })
}

/// -------------------
/// TEST
/// -------------------
#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Example {
        hello: String,
        multi: String,
    }

    #[test]
    fn fills_placeholders() {
        assert_eq!(fill("Bonjour {nom}, tu as {age} ans", &[("nom", &"Léa"), ("age", &30)]), "Bonjour Léa, tu as 30 ans");
        assert_eq!(fill("{x} et {x}", &[("x", &1)]), "1 et 1");
        assert_eq!(fill("rien à remplacer", &[]), "rien à remplacer");
    }

    #[test]
    fn loads_toml_and_normalizes_line_endings() {
        let toml_text = "hello = \"salut\"\r\nmulti = \"\"\"\r\nligne 1\r\nligne 2\"\"\"\r\n";
        let example: Example = load("test", toml_text);
        assert_eq!(example.hello, "salut");
        assert_eq!(example.multi, "ligne 1\nligne 2");
    }

    #[test]
    #[should_panic(expected = "crates/test/messages.toml est invalide")]
    fn missing_text_is_reported() {
        let _: Example = load("test", "hello = \"salut\"");
    }
}

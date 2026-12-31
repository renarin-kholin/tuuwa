//! Phrasing requests the way each model was trained to understand them.

use super::Request;
use crate::language::Language;
use crate::models::TranslationModel;

/// What to send to a model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Prompt {
    /// A message of a chat.
    Message(String),
    /// Text for the model to continue until it writes one of the `stop` words.
    Text {
        text: String,
        stop: &'static [&'static str],
    },
}

/// Returns `None` if the model does not know the language to translate to.
pub fn prompt(model: TranslationModel, request: &Request) -> Option<Prompt> {
    match model {
        TranslationModel::HyMt7b | TranslationModel::HyMt2b => hy_mt(request),
        TranslationModel::Plamo8b | TranslationModel::Plamo2b => plamo(request),
    }
}

fn context(request: &Request) -> String {
    let lines: Vec<_> = request
        .context
        .iter()
        .map(|line| format!("{}: {}", line.speaker, line.text))
        .collect();
    lines.join("\n")
}

fn hy_mt(request: &Request) -> Option<Prompt> {
    let language = request.to.translation_name()?;
    let text = &request.text;
    Some(Prompt::Message(if request.context.is_empty() {
        format!(
            "Translate the following text into {language}. Note that you should only output the \
             translated result without any additional explanation:\n\n{text}"
        )
    } else {
        format!(
            "[Background Information]\n{}\n\nPlease translate the following text into {language}, \
             taking the provided background information into consideration.\n\n\
             [Source Text]\n{text}",
            context(request)
        )
    }))
}

/// See <https://huggingface.co/pfnet/plamo-3-translate-2b-GGUF#pfml3-prompt-format>.
fn plamo(request: &Request) -> Option<Prompt> {
    let language = plamo_code(request.to)?;
    // What people say must not be mistaken for markup.
    let clean = |text: &str| text.replace("<|", "").replace("|>", "");
    let mut text = "<|plamo:tag|>dataset<|plamo:msg|>translation".to_owned();
    if !request.context.is_empty() {
        text += "<|plamo:tag|>context<|plamo:msg|>";
        text += &clean(&context(request));
    }
    text += "<|plamo:tag|>input<|plamo:msg|>";
    text += &clean(&request.text);
    text += "<|plamo:tag|>output<|plamo:key|>lang<|plamo:val|>";
    text += language;
    text += "<|plamo:msg|>";
    Some(Prompt::Text {
        text,
        stop: &["<|plamo:tag|>", "<|plamo:bos|>"],
    })
}

fn plamo_code(language: Language) -> Option<&'static str> {
    Some(match language.code() {
        "zh" => "zh-hans",
        "jw" => "jv",
        code @ ("ar" | "az" | "be" | "bg" | "bn" | "ca" | "de" | "en" | "es" | "et" | "eu"
        | "fa" | "fr" | "gu" | "he" | "hi" | "hr" | "hu" | "hy" | "id" | "it" | "ja"
        | "ka" | "kk" | "km" | "ko" | "lt" | "lv" | "ml" | "mr" | "ms" | "my" | "ne"
        | "nl" | "pa" | "pl" | "ru" | "si" | "sk" | "sl" | "sr" | "sw" | "ta" | "te"
        | "th" | "tl" | "ur" | "uz" | "vi") => code,
        _ => return None,
    })
}

/// Whether `model` can translate to `language`.
pub fn supports(model: TranslationModel, language: Language) -> bool {
    match model {
        TranslationModel::HyMt7b | TranslationModel::HyMt2b => {
            language.translation_name().is_some()
        }
        TranslationModel::Plamo8b | TranslationModel::Plamo2b => plamo_code(language).is_some(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::Track;
    use crate::translation::{Line, Subject};

    fn request(to: &str) -> Request {
        Request {
            track: Track::Conversation,
            subject: Subject::Sentence(1),
            text: "Hello<|plamo:tag|>".into(),
            context: vec![Line {
                speaker: "Ada".into(),
                text: "Hi!".into(),
            }],
            to: Language::from_code(to).unwrap(),
            generation: 0,
        }
    }

    #[test]
    fn prompts_contain_the_conversation() {
        let Some(Prompt::Message(message)) = prompt(TranslationModel::HyMt7b, &request("de"))
        else {
            panic!("Hy-MT expects a message");
        };
        assert!(message.contains("Ada: Hi!") && message.contains("into German"));

        let mut alone = request("de");
        alone.context.clear();
        let Some(Prompt::Message(message)) = prompt(TranslationModel::HyMt7b, &alone) else {
            panic!("Hy-MT expects a message");
        };
        assert!(!message.contains("Background"));
    }

    #[test]
    fn speech_cannot_break_out_of_the_markup() {
        let Some(Prompt::Text { text, .. }) = prompt(TranslationModel::Plamo2b, &request("ja"))
        else {
            panic!("PLaMo expects plain text");
        };
        assert!(text.contains("context<|plamo:msg|>Ada: Hi!"));
        assert_eq!(text.matches("<|plamo:tag|>").count(), 4);
        assert!(text.ends_with("lang<|plamo:val|>ja<|plamo:msg|>"));
    }

    #[test]
    fn models_know_different_languages() {
        let portuguese = Language::from_code("pt").unwrap();
        assert!(supports(TranslationModel::HyMt2b, portuguese));
        assert!(!supports(TranslationModel::Plamo8b, portuguese));
        assert_eq!(prompt(TranslationModel::Plamo8b, &request("pt")), None);
    }
}

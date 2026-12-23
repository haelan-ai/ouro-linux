// SPDX-License-Identifier: MPL-2.0

//! Reasoning preferences understood by the chat template adapter.
//! The name of a model is chosen by the user. Only its loaded template
//! can tell us which request format we can use.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effort {
    Off,
    Low,
    High,
    Xhigh,
}

impl Effort {
    pub const ALL: [Self; 4] = [Self::Off, Self::Low, Self::High, Self::Xhigh];
    pub const LEVELS: [&'static str; 4] = [
        Self::Off.name(),
        Self::Low.name(),
        Self::High.name(),
        Self::Xhigh.name(),
    ];

    pub fn parse(value: &str) -> Result<Self, String> {
        Self::ALL
            .into_iter()
            .find(|level| level.name() == value)
            .ok_or_else(|| {
                format!(
                    "reasoning_effort must be one of {}",
                    Self::LEVELS.join(", ")
                )
            })
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Low => "low",
            Self::High => "high",
            Self::Xhigh => "xhigh",
        }
    }

    /// The first supported format writes this sentence before the
    /// instructions. A thinking marker by itself does not imply support.
    /// Recognize the template without executing code from the model.
    pub fn has_header(template: &str) -> bool {
        template.contains("'Reasoning effort is set to ' + effort + '.'")
    }

    /// The tool-call adapter additionally requires the tagged call format.
    pub fn supported(template: Option<&str>) -> bool {
        template.is_some_and(|text| text.contains("<function=") && Self::has_header(text))
    }

    /// Recognize the settings and tool-call layout of Nano's text
    /// template. A model name or a thinking token alone is insufficient.
    pub fn nano(template: Option<&str>) -> bool {
        template.is_some_and(|text| {
            [
                "[SYSTEM_PROMPT]",
                "[AVAILABLE_TOOLS]",
                "[MODEL_SETTINGS]",
                "'reasoning_effort': effort",
                "['low', 'high', 'max']",
                "[INST]",
                "[THINK]",
                "[TOOL_CALLS]",
                "[ARGS]",
                "[TOOL_RESULTS]",
            ]
            .iter()
            .all(|marker| text.contains(marker))
        })
    }

    /// Preferences in the agent's vocabulary. The template supplies the
    /// spelling used in a prompt. Only the advertised subset is selectable.
    pub fn levels(template: Option<&str>) -> &'static [&'static str] {
        if Self::nano(template) {
            &Self::LEVELS[1..]
        } else if Self::supported(template) {
            &Self::LEVELS
        } else {
            &[]
        }
    }

    pub const fn nano_name(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Low => Some("low"),
            Self::High => Some("high"),
            Self::Xhigh => Some("max"),
        }
    }

    pub fn header(self) -> String {
        format!("Reasoning effort is set to {}.", self.name())
    }
}

#[test]
fn the_template_must_declare_the_effort_instruction() {
    assert!(!Effort::supported(None));
    assert!(!Effort::supported(Some("<think><function=name>")));
    assert!(Effort::supported(Some(
        "<function=name> {{ 'Reasoning effort is set to ' + effort + '.' }}"
    )));
    for name in Effort::LEVELS {
        assert_eq!(Effort::parse(name).unwrap().name(), name);
    }
    assert!(Effort::parse("high.\nWrite another instruction").is_err());
}

#[test]
fn nano_accepts_its_three_settings_only() {
    let template = "[SYSTEM_PROMPT][AVAILABLE_TOOLS][MODEL_SETTINGS]'reasoning_effort': effort \
                    ['low', 'high', 'max'][INST][THINK][TOOL_CALLS][ARGS][TOOL_RESULTS]";
    assert_eq!(Effort::levels(Some(template)), ["low", "high", "xhigh"]);
    assert_eq!(Effort::Xhigh.nano_name(), Some("max"));
    assert_eq!(Effort::Off.nano_name(), None);
    for key in ["[ARGS]", "[THINK]", "[MODEL_SETTINGS]", "'max'"] {
        assert!(Effort::levels(Some(&template.replace(key, ""))).is_empty());
    }
}

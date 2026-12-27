//! Operator button definitions and their grouping in the console.

use crate::now_playing_provider::FakeChange;
use crate::operator::{DiagnosticPattern, ProviderCommand, VideoCommand, VideoMode};

use super::TuiApp;

// ---------- Buttons ----------

#[derive(Clone, Debug, PartialEq)]
pub enum ButtonKind {
    Viewport,
    Diagnostic(DiagnosticPattern),
    Application,
    GrayEditor,
    JpegEditor,
    Provider(ProviderCommand),
    Video(VideoCommand),
    SeekEditor,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    pub label: String,
    pub kind: ButtonKind,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub title: String,
    pub buttons: Vec<Button>,
}

impl TuiApp {
    pub(super) fn build_groups(fake_provider_enabled: bool) -> Vec<Group> {
        let mut groups = vec![
            Group {
                title: "Application".to_string(),
                buttons: vec![
                    Button {
                        label: "Show UI".to_string(),
                        kind: ButtonKind::Application,
                    },
                    Button {
                        label: "Viewport: Auto".to_string(),
                        kind: ButtonKind::Viewport,
                    },
                ],
            },
            Group {
                title: "Diagnostic".to_string(),
                buttons: vec![
                    Button {
                        label: "White".to_string(),
                        kind: ButtonKind::Diagnostic(DiagnosticPattern::White),
                    },
                    Button {
                        label: "Black".to_string(),
                        kind: ButtonKind::Diagnostic(DiagnosticPattern::Black),
                    },
                    Button {
                        label: "Horizontal".to_string(),
                        kind: ButtonKind::Diagnostic(DiagnosticPattern::Horizontal),
                    },
                    Button {
                        label: "Checkerboard".to_string(),
                        kind: ButtonKind::Diagnostic(DiagnosticPattern::Checkerboard),
                    },
                    Button {
                        label: "Border".to_string(),
                        kind: ButtonKind::Diagnostic(DiagnosticPattern::Border),
                    },
                    Button {
                        label: "Corners".to_string(),
                        kind: ButtonKind::Diagnostic(DiagnosticPattern::Corners),
                    },
                ],
            },
            Group {
                title: "Gray8".to_string(),
                buttons: vec![
                    Button {
                        label: "Gradient".to_string(),
                        kind: ButtonKind::Diagnostic(DiagnosticPattern::GrayGradient),
                    },
                    Button {
                        label: "Bars".to_string(),
                        kind: ButtonKind::Diagnostic(DiagnosticPattern::GrayBars),
                    },
                    Button {
                        label: "Gray…".to_string(),
                        kind: ButtonKind::GrayEditor,
                    },
                ],
            },
            Group {
                title: "Images".to_string(),
                buttons: vec![Button {
                    label: "JPEG…".to_string(),
                    kind: ButtonKind::JpegEditor,
                }],
            },
        ];
        if fake_provider_enabled {
            groups.push(Self::now_playing_group());
        }
        groups.push(Self::video_group());
        if fake_provider_enabled {
            groups.push(Self::test_provider_group());
        }
        groups
    }

    fn now_playing_group() -> Group {
        Group {
            title: "Music provider".into(),
            buttons: vec![
                Button {
                    label: "Status".to_string(),
                    kind: ButtonKind::Provider(ProviderCommand::Status),
                },
                Button {
                    label: "Refresh".to_string(),
                    kind: ButtonKind::Provider(ProviderCommand::Refresh),
                },
            ],
        }
    }

    fn video_group() -> Group {
        Group {
            title: "Video".to_string(),
            buttons: [
                ("Play Bayer", VideoCommand::Play(VideoMode::Bayer)),
                ("Play threshold", VideoCommand::Play(VideoMode::Threshold)),
                ("Play blue noise", VideoCommand::Play(VideoMode::BlueNoise)),
                ("Pause / Resume", VideoCommand::PauseResume),
                ("Stop", VideoCommand::Stop),
                ("Status", VideoCommand::Status),
            ]
            .into_iter()
            .map(|(label, command)| Button {
                label: label.to_string(),
                kind: ButtonKind::Video(command),
            })
            .collect(),
        }
    }

    fn test_provider_group() -> Group {
        Group {
            title: "Test provider".to_string(),
            buttons: vec![
                Button {
                    label: "Play".to_string(),
                    kind: ButtonKind::Provider(ProviderCommand::Fake(FakeChange::Play)),
                },
                Button {
                    label: "Pause".to_string(),
                    kind: ButtonKind::Provider(ProviderCommand::Fake(FakeChange::Pause)),
                },
                Button {
                    label: "Next".to_string(),
                    kind: ButtonKind::Provider(ProviderCommand::Fake(FakeChange::Next)),
                },
                Button {
                    label: "Seek…".to_string(),
                    kind: ButtonKind::SeekEditor,
                },
                Button {
                    label: "Fail".to_string(),
                    kind: ButtonKind::Provider(ProviderCommand::Fake(FakeChange::Fail)),
                },
                Button {
                    label: "Recover".to_string(),
                    kind: ButtonKind::Provider(ProviderCommand::Fake(FakeChange::Recover)),
                },
                Button {
                    label: "Slow".to_string(),
                    kind: ButtonKind::Provider(ProviderCommand::Fake(FakeChange::Slow)),
                },
                Button {
                    label: "Normal".to_string(),
                    kind: ButtonKind::Provider(ProviderCommand::Fake(FakeChange::Normal)),
                },
            ],
        }
    }
}

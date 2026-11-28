use super::*;

const EMPTY: Descriptor = Descriptor {
    owner: "base",
    version: 1,
    api: API_VERSION,
    default_enabled: true,
    requires: &[],
    capabilities: &[],
    contributions: &[],
};
fn empty_panel(_: &mut egui::Ui, _: PanelContext<'_>) -> Option<&'static str> {
    None
}

const BASE_PANEL: Contribution = Contribution {
    id: "base/panel",
    label: "Base panel",
    role: ContributionRole::Panel { draw: empty_panel },
};
const PANEL_EXTENSION: Descriptor = Descriptor {
    capabilities: &[Capability::Panel],
    contributions: &[BASE_PANEL],
    ..EMPTY
};

#[test]
fn component_widgets_bind_to_one_supported_schema_and_follow_activation() -> Result<()> {
    use zeph_render::components::VISUAL_OFFSET_ID;

    fn draw(_: &mut egui::Ui, _: ComponentWidgetContext<'_>) -> Option<ComponentFieldEdits> {
        None
    }
    const WIDGET: Contribution = Contribution {
        id: "base/offset",
        label: "Offset tools",
        role: ContributionRole::ComponentWidget {
            component: VISUAL_OFFSET_ID,
            schema_version: 1,
            draw,
        },
    };
    const VALID: Descriptor = Descriptor {
        capabilities: &[Capability::PropertyEditor],
        contributions: &[WIDGET],
        ..EMPTY
    };
    const WRONG_SCHEMA: &[Descriptor] = &[Descriptor {
        contributions: &[Contribution {
            role: ContributionRole::ComponentWidget {
                component: VISUAL_OFFSET_ID,
                schema_version: 99,
                draw,
            },
            ..WIDGET
        }],
        ..VALID
    }];
    const DUPLICATE_TARGET: &[Descriptor] = &[Descriptor {
        contributions: &[
            WIDGET,
            Contribution {
                id: "base/second",
                ..WIDGET
            },
        ],
        ..VALID
    }];
    let capabilities = &[Capability::PropertyEditor];
    let active = Registry::new(&[VALID], capabilities, &BTreeMap::new())?;
    assert_eq!(
        active.component_widget(VISUAL_OFFSET_ID).unwrap().id,
        WIDGET.id
    );
    let inactive = Registry::new(
        &[VALID],
        capabilities,
        &BTreeMap::from([("base".to_owned(), false)]),
    )?;
    assert!(inactive.component_widget(VISUAL_OFFSET_ID).is_none());
    for (descriptors, message) in [
        (WRONG_SCHEMA, "unsupported"),
        (DUPLICATE_TARGET, "multiple component widgets"),
    ] {
        let error = Registry::new(descriptors, capabilities, &BTreeMap::new()).unwrap_err();
        assert!(error.to_string().contains(message));
    }
    Ok(())
}

#[test]
fn rejected_owners_and_contribution_collisions() {
    const DUPLICATE_OWNERS: &[Descriptor] = &[EMPTY, EMPTY];
    const DUPLICATE_IDS: &[Descriptor] = &[Descriptor {
        contributions: &[BASE_PANEL, BASE_PANEL],
        ..PANEL_EXTENSION
    }];
    const WRONG_NAMESPACE: &[Descriptor] = &[Descriptor {
        owner: "other",
        ..PANEL_EXTENSION
    }];
    const EXTRA_SLASH: &[Descriptor] = &[Descriptor {
        contributions: &[Contribution {
            id: "base/panel/nested",
            ..BASE_PANEL
        }],
        ..PANEL_EXTENSION
    }];
    for (descriptors, diagnostic) in [
        (DUPLICATE_OWNERS, "duplicate extension owner"),
        (DUPLICATE_IDS, "duplicate contribution ID"),
        (WRONG_NAMESPACE, "must use namespace"),
        (EXTRA_SLASH, "must use namespace"),
    ] {
        let error = Registry::new(descriptors, &[Capability::Panel], &BTreeMap::new()).unwrap_err();
        assert!(error.to_string().contains(diagnostic), "{error}");
    }
}

#[test]
fn incompatible_registrations_report_why_they_cannot_activate() {
    const DESCRIPTORS: &[Descriptor] = &[
        Descriptor {
            owner: "next-api",
            api: API_VERSION + 1,
            ..EMPTY
        },
        PANEL_EXTENSION,
        Descriptor {
            owner: "missing",
            requires: &[Dependency {
                owner: "uninstalled",
                version: 1,
            }],
            ..EMPTY
        },
        Descriptor {
            owner: "mismatched",
            requires: &[Dependency {
                owner: "base",
                version: 2,
            }],
            ..EMPTY
        },
    ];
    let registry = Registry::new(DESCRIPTORS, &[], &BTreeMap::new()).unwrap();
    let newer_api = format!("extension API v{}", API_VERSION + 1);

    for (status, diagnostic) in registry.status().iter().zip([
        newer_api.as_str(),
        "does not support capability Panel",
        "Missing dependency uninstalled v1",
        "requires v2, found v1",
    ]) {
        assert!(status.requested && !status.active);
        assert!(status.reason.as_ref().unwrap().contains(diagnostic));
    }
    assert_eq!(registry.active().count(), 0);
    assert!(registry.find(BASE_PANEL.id).is_none());
}

#[test]
fn dependent_contributions_follow_effective_activation_without_changing_preferences() {
    const DESCRIPTORS: &[Descriptor] = &[
        Descriptor {
            owner: "top",
            requires: &[Dependency {
                owner: "middle",
                version: 1,
            }],
            contributions: &[Contribution {
                id: "top/panel",
                ..BASE_PANEL
            }],
            ..PANEL_EXTENSION
        },
        Descriptor {
            owner: "middle",
            requires: &[Dependency {
                owner: "base",
                version: 1,
            }],
            ..EMPTY
        },
        Descriptor {
            default_enabled: false,
            ..PANEL_EXTENSION
        },
    ];
    let mut requested = BTreeMap::from([("uninstalled".to_owned(), false)]);
    let before = Registry::new(DESCRIPTORS, &[Capability::Panel], &requested).unwrap();
    assert!(before.find("top/panel").is_none());
    assert!(before.find(BASE_PANEL.id).is_none());
    assert_eq!(before.status().len(), DESCRIPTORS.len());
    assert!(before.status()[0].requested && !before.status()[0].active);
    assert!(before.status()[1].requested && !before.status()[1].active);
    assert!(!before.status()[2].requested && !before.status()[2].active);
    assert_eq!(
        before.status()[0].reason.as_deref(),
        Some("Dependency middle is inactive.")
    );

    requested.insert("base".to_owned(), true);
    let enabled = Registry::new(DESCRIPTORS, &[Capability::Panel], &requested).unwrap();
    assert!(enabled.status().iter().all(|status| status.active));
    assert_eq!(
        enabled
            .active()
            .map(|contribution| contribution.id)
            .collect::<Vec<_>>(),
        ["top/panel", BASE_PANEL.id]
    );
    assert!(enabled.find("top/panel").is_some());

    requested.insert("base".to_owned(), false);
    let disabled = Registry::new(DESCRIPTORS, &[Capability::Panel], &requested).unwrap();
    assert!(disabled.active().next().is_none());
    assert!(disabled.status()[0].requested);
    assert_eq!(requested.get("uninstalled"), Some(&false));
}

#[test]
fn cycles_block_their_members_and_consumers_without_blocking_independent_owners() {
    const DESCRIPTORS: &[Descriptor] = &[
        Descriptor {
            owner: "consumer",
            requires: &[Dependency {
                owner: "first",
                version: 1,
            }],
            ..EMPTY
        },
        Descriptor {
            owner: "first",
            requires: &[Dependency {
                owner: "second",
                version: 1,
            }],
            ..EMPTY
        },
        Descriptor {
            owner: "second",
            default_enabled: false,
            requires: &[Dependency {
                owner: "first",
                version: 1,
            }],
            ..EMPTY
        },
        PANEL_EXTENSION,
    ];
    let registry = Registry::new(DESCRIPTORS, &[Capability::Panel], &BTreeMap::new()).unwrap();
    assert_eq!(
        registry.status()[0].reason.as_deref(),
        Some("Dependency first is inactive.")
    );
    for status in &registry.status()[1..3] {
        assert!(!status.active);
        assert!(status.reason.as_ref().unwrap().contains("Dependency cycle"));
    }
    assert!(registry.find(BASE_PANEL.id).is_some());
}

#[test]
fn contributions_require_declared_capabilities_and_owned_recipe_targets() {
    const ACTION: Contribution = Contribution {
        id: "base/register",
        label: "Register recipe",
        role: ContributionRole::Action {
            operation: ActionOperation::RegisterRecipe {
                contribution: "base/recipe",
            },
        },
    };
    const RECIPE: Contribution = Contribution {
        id: "base/recipe",
        label: "Recipe",
        role: ContributionRole::Recipe {
            source: "assets/example.json",
            target: "assets/copy.json",
        },
    };
    const UNDECLARED: &[Descriptor] = &[Descriptor {
        contributions: &[BASE_PANEL],
        ..EMPTY
    }];
    const WRONG_ROLE: &[Descriptor] = &[Descriptor {
        capabilities: &[Capability::Action, Capability::Panel],
        contributions: &[
            ACTION,
            Contribution {
                role: ContributionRole::Panel { draw: empty_panel },
                ..RECIPE
            },
        ],
        ..EMPTY
    }];
    const OTHER_OWNER: &[Descriptor] = &[
        Descriptor {
            capabilities: &[Capability::Action],
            contributions: &[Contribution {
                role: ContributionRole::Action {
                    operation: ActionOperation::RegisterRecipe {
                        contribution: "other/recipe",
                    },
                },
                ..ACTION
            }],
            ..EMPTY
        },
        Descriptor {
            owner: "other",
            capabilities: &[Capability::Recipe],
            contributions: &[Contribution {
                id: "other/recipe",
                ..RECIPE
            }],
            ..EMPTY
        },
    ];
    const VALID: &[Descriptor] = &[Descriptor {
        capabilities: &[Capability::Action, Capability::Recipe],
        contributions: &[ACTION, RECIPE],
        ..EMPTY
    }];
    let supported = [Capability::Action, Capability::Panel, Capability::Recipe];
    for (descriptors, diagnostic) in [
        (UNDECLARED, "undeclared capability"),
        (WRONG_ROLE, "must reference a recipe contribution"),
        (OTHER_OWNER, "must reference a recipe contribution"),
    ] {
        let error = Registry::new(descriptors, &supported, &BTreeMap::new()).unwrap_err();
        assert!(error.to_string().contains(diagnostic), "{error}");
    }
    let registry = Registry::new(VALID, &supported, &BTreeMap::new()).unwrap();
    assert!(registry.find(ACTION.id).is_some());
    assert!(registry.find(RECIPE.id).is_some());
}

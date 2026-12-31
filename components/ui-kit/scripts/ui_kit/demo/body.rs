pub fn run(_cx: &mut Cx, _input: Input) -> Result<Output, Error> {
    Ok(Output {
        modal: Modal {
            trigger: "Open modal".to_string(),
            title: "Confirm deployment".to_string(),
            body: "Press Escape, click the backdrop, or click Cancel to close this dialog.".to_string(),
            confirm_label: "Deploy".to_string(),
        },
        drawer: Drawer {
            trigger: "Open drawer".to_string(),
            title: "Workspace settings".to_string(),
            body: "Slide-over panel with accessible dialog semantics and Escape-key dismissal.".to_string(),
        },
        tabs: Tabs {
            tab1_label: "Overview".to_string(),
            tab1_body: "Server-rendered HTML with zero-dependency local state.".to_string(),
            tab2_label: "Activity".to_string(),
            tab2_body: "Active tab syncs to ?tab= in the URL automatically.".to_string(),
            tab3_label: "Settings".to_string(),
            tab3_body: "Light and dark mode via CSS custom properties.".to_string(),
        },
        dropdown: Dropdown {
            label: "Actions".to_string(),
            item1: "Duplicate".to_string(),
            item2: "Export CSV".to_string(),
            item3: "Archive".to_string(),
        },
        toast: Toast {
            title: "Changes saved".to_string(),
            body: "Your workspace preferences have been updated.".to_string(),
        },
        rows: vec![
            Member { name: "Ada Lovelace".to_string(), role: "Owner".to_string(), status: "Active".to_string() },
            Member { name: "Grace Hopper".to_string(), role: "Admin".to_string(), status: "Active".to_string() },
        ],
    })
}

use super::*;
use crate::model::{Collection, RequestDef};
use ratatui::crossterm::event::{KeyCode, KeyModifiers};

mod body_editor;
mod editing;
mod execution_and_settings;
mod mouse_and_layout;
mod navigation;

    fn temp_store() -> (Store, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("yap-ui-{}", uuid::Uuid::new_v4()));
        let store = Store::at(&dir);
        store.ensure_layout().unwrap();
        (store, dir)
    }

    fn app_with(
        collections: Vec<Collection>,
        envs: Vec<(&str, &[(&str, &str)])>,
    ) -> (App, std::path::PathBuf) {
        let (store, dir) = temp_store();
        for collection in collections {
            store.save_collection(&collection).unwrap();
        }
        for (name, variables) in envs {
            let mut env = Environment::new(name);
            for (key, value) in variables {
                env.set(key, value);
            }
            store.save_env(&env).unwrap();
        }
        (App::load(&store, None).unwrap(), dir)
    }

    fn collections() -> Vec<Collection> {
        let mut demo = Collection::new("demo");
        demo.requests
            .push(RequestDef::new("list users", "GET", "{{base_url}}/users"));
        demo.requests.push(RequestDef::new(
            "create user",
            "POST",
            "https://api.test/users",
        ));
        let mut other = Collection::new("other");
        other
            .requests
            .push(RequestDef::new("health", "GET", "https://api.test/health"));
        vec![demo, other]
    }

    fn app_handle(app: &mut App, code: KeyCode) {
        app.handle_key(code, KeyModifiers::NONE);
    }


    fn type_text(app: &mut App, text: &str) {
        for ch in text.chars() {
            app.handle_key(KeyCode::Char(ch), KeyModifiers::NONE);
        }
    }


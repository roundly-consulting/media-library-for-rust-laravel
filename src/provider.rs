use std::sync::Arc;

use laravel::config::{Config, Env};
use laravel::container::{Container, Registrar};
use laravel::embed::Embedded;
use laravel::foundation::ServiceProvider;
use laravel::http::middleware::ValidateSignature;
use package_toolkit_for_rust_laravel::translation;

use crate::buckets::{HasMedia, ModelDefinition, ModelRegistry};
use crate::{MediaConfig, MediaLibraryApi, MediaLibraryManager, NAMESPACE};

static LANG: Embedded = laravel::embed!("resources/lang");

laravel::db::migrations!(fn migrations = "database/migrations");

/// Registers the package: its config, translations, API, migrations, commands, the signed
/// stream route and the host models that own media.
///
/// ```ignore
/// providers.add(MediaLibraryServiceProvider::default().model::<Post>().model::<User>());
/// ```
#[derive(Debug, Clone, Default)]
pub struct MediaLibraryServiceProvider {
    models: Vec<fn(&Config) -> ModelDefinition>,
}

impl MediaLibraryServiceProvider {
    /// Registers `M` as a media owner, so its buckets and variants apply to its media. Its
    /// buckets are built in `register`, once the configuration is final.
    #[must_use]
    pub fn model<M: HasMedia>(mut self) -> Self {
        self.models.push(ModelDefinition::configured::<M>);
        self
    }
}

impl ServiceProvider for MediaLibraryServiceProvider {
    fn config(&self, config: &mut Config, env: &Env) {
        package_toolkit_for_rust_laravel::configure(config, env);
        config.discover(env!("CARGO_CRATE_NAME"), env);
    }

    fn register(&self, app: &mut Registrar) {
        app.discover(env!("CARGO_CRATE_NAME"));
        translation::register(NAMESPACE, &LANG);
        let mut models = ModelRegistry::default();
        for definition in &self.models {
            models.insert(definition(app.config()));
        }
        app.instance(models);
        app.instance_as(Arc::new(MediaLibraryManager) as Arc<dyn MediaLibraryApi>);
        let config = app.config().section::<MediaConfig>().clone();
        if config.run_migrations {
            app.migrations().add(migrations());
        }
        if config.stream_enabled {
            let prefix = format!("/{}", config.stream_route_prefix.trim_matches('/'));
            app.routing().routes(move |route| {
                route
                    .get(&format!("{prefix}/{{media}}/{{variant?}}"), crate::http::stream)
                    .middleware(ValidateSignature);
            });
        }
    }

    fn boot(&self, app: &Container) -> impl Future<Output = laravel::Result<()>> + Send {
        let checked = app
            .config()
            .section::<MediaConfig>()
            .validate()
            .map_err(laravel::Error::from);
        std::future::ready(checked)
    }
}

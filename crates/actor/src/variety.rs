use std::any::TypeId;
use std::sync::{Arc, Mutex};

use bevy::ecs::world::EntityWorldMut;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;

use crate::asset::Actor;
use crate::scene::ActorInstance;

type ComponentFactory = Arc<dyn Fn(&mut EntityWorldMut<'_>) + Send + Sync>;

/// A named set of components installed on actors when they spawn.
pub struct ActorVariety {
    name: Box<str>,
    parent: Option<Box<str>>,
    factories: Vec<(TypeId, ComponentFactory)>,
}

impl ActorVariety {
    pub fn new(name: impl Into<Box<str>>) -> Self {
        Self {
            name: name.into(),
            parent: None,
            factories: Vec::new(),
        }
    }

    pub fn extends(mut self, parent: impl Into<Box<str>>) -> Self {
        self.parent = Some(parent.into());
        self
    }

    /// Clones the component for each actor.
    pub fn with<C: Component + Clone>(self, component: C) -> Self {
        self.with_factory(move || component.clone())
    }

    /// Runs the factory for each actor.
    pub fn with_factory<C: Component>(
        mut self,
        factory: impl Fn() -> C + Send + Sync + 'static,
    ) -> Self {
        self.factories.push((
            TypeId::of::<C>(),
            Arc::new(move |entity| {
                entity.insert(factory());
            }),
        ));
        self
    }
}

/// Adds game-defined actor varieties to an app.
pub trait RegisterActorVarietyExt {
    fn register_actor_variety(&mut self, variety: ActorVariety) -> &mut Self;
}

impl RegisterActorVarietyExt for App {
    fn register_actor_variety(&mut self, variety: ActorVariety) -> &mut Self {
        self.init_resource::<ActorVarieties>()
            .world_mut()
            .resource_mut::<ActorVarieties>()
            .by_name
            .insert(variety.name.clone(), variety);
        self
    }
}

/// Game-defined varieties available to actor spawning and persistence.
#[derive(Default, Resource)]
pub struct ActorVarieties {
    by_name: HashMap<Box<str>, ActorVariety>,
    reported: Mutex<HashSet<AssetId<Actor>>>,
}

impl ActorVarieties {
    /// Resolves the actor's variety and its ancestors in component insertion
    /// order.
    pub fn prepare(&self, handle: &Handle<Actor>, actor: &Actor) -> PreparedActorVariety {
        let Some(name) = actor.variety() else {
            return PreparedActorVariety::default();
        };
        match self.resolve(name) {
            Ok(variety) => variety,
            Err(error) => {
                if self.reported.lock().unwrap().insert(handle.id()) {
                    error!("Actor {:?} ({:?}): {error}", actor.name(), handle.path());
                }
                PreparedActorVariety::default()
            }
        }
    }

    fn resolve(&self, name: &str) -> Result<PreparedActorVariety, String> {
        let mut ancestors: Vec<&ActorVariety> = Vec::new();
        let mut next = Some(name);
        while let Some(current) = next {
            if ancestors.iter().any(|variety| &*variety.name == current) {
                let mut chain: Vec<_> = ancestors.iter().map(|variety| &*variety.name).collect();
                chain.push(current);
                return Err(format!(
                    "actor variety extends cycle: {}",
                    chain.join(" -> ")
                ));
            }
            let variety = self
                .by_name
                .get(current)
                .ok_or_else(|| match ancestors.last() {
                    Some(child) => format!(
                        "actor variety {:?} extends unknown variety {current:?}",
                        child.name
                    ),
                    None => format!("unknown actor variety {current:?}"),
                })?;
            ancestors.push(variety);
            next = variety.parent.as_deref();
        }
        Ok(PreparedActorVariety(
            ancestors
                .into_iter()
                .rev()
                .flat_map(|variety| variety.factories.iter().cloned())
                .collect(),
        ))
    }
}

#[derive(Component)]
pub(super) struct VarietyApplied;

/// Component factories resolved from one actor definition.
#[derive(Default)]
pub struct PreparedActorVariety(Vec<(TypeId, ComponentFactory)>);

impl PreparedActorVariety {
    pub(super) fn contains(&self, id: TypeId) -> bool {
        self.0.iter().any(|(type_id, _)| *type_id == id)
    }

    /// Installs the components and marks the instance as initialized.
    pub fn insert(self, entity: &mut EntityWorldMut<'_>) {
        for (_, factory) in self.0 {
            factory(entity);
        }
        entity.insert(VarietyApplied);
    }
}

pub(super) fn apply_actor_varieties(
    mut commands: Commands,
    actors: Query<(Entity, &ActorInstance), Without<VarietyApplied>>,
    definitions: Res<Assets<Actor>>,
    varieties: Res<ActorVarieties>,
) {
    for (entity, instance) in &actors {
        if let Some(actor) = definitions.get(&instance.0) {
            let variety = varieties.prepare(&instance.0, actor);
            commands
                .entity(entity)
                .queue(move |mut entity: EntityWorldMut| {
                    variety.insert(&mut entity);
                });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inheritance_reports_cycles_and_unknown_parents() {
        let mut app = App::new();
        app.register_actor_variety(ActorVariety::new("a").extends("b"))
            .register_actor_variety(ActorVariety::new("b").extends("a"))
            .register_actor_variety(ActorVariety::new("other").extends("unknown"));
        let varieties = app.world().resource::<ActorVarieties>();
        assert_eq!(
            varieties.resolve("a").err().unwrap(),
            "actor variety extends cycle: a -> b -> a"
        );
        assert_eq!(
            varieties.resolve("other").err().unwrap(),
            "actor variety \"other\" extends unknown variety \"unknown\""
        );
    }
}

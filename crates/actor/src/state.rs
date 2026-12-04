use std::any::{TypeId, type_name};
use std::collections::BTreeMap;

use bevy::ecs::archetype::Archetype;
use bevy::ecs::change_detection::Tick;
use bevy::ecs::component::ComponentId;
use bevy::ecs::world::{EntityRef, EntityWorldMut};
use bevy::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use uuid::Uuid;

use crate::PreparedActorVariety;

/// A named component eligible for actor persistence after registration.
pub trait ActorState: Component + Default + Serialize + DeserializeOwned {
    const NAME: &'static str;
}

/// A persistent identity generated when an actor instance is spawned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Component)]
pub struct ActorUuid(pub Uuid);

impl Default for ActorUuid {
    fn default() -> Self {
        Self(Uuid::new_v4())
    }
}

/// Registers actor state codecs by their stable serialized names.
pub trait RegisterActorStateExt {
    fn register_actor_state<T: ActorState>(&mut self) -> &mut Self;
}

impl RegisterActorStateExt for App {
    fn register_actor_state<T: ActorState>(&mut self) -> &mut Self {
        self.init_resource::<ActorStateRegistry>();
        let world = self.world_mut();
        let component = world.register_component::<T>();
        world
            .resource_mut::<ActorStateRegistry>()
            .register::<T>(component);
        self
    }
}

#[derive(Component)]
struct UnknownActorState(Map<String, Value>);

type InsertState = Box<dyn FnOnce(&mut EntityWorldMut<'_>)>;
type DecodeState = fn(Value) -> serde_json::Result<InsertState>;

struct Codec {
    type_id: TypeId,
    component: ComponentId,
    type_name: &'static str,
    encode: fn(&EntityRef<'_>) -> serde_json::Result<Option<Value>>,
    decode: DecodeState,
    changed: fn(&EntityRef<'_>, Tick, Tick) -> bool,
}

/// All state components registered for save and load.
#[derive(Default, Resource)]
pub struct ActorStateRegistry(BTreeMap<&'static str, Codec>);

impl ActorStateRegistry {
    fn register<T: ActorState>(&mut self, component: ComponentId) {
        let type_id = TypeId::of::<T>();
        let type_name = type_name::<T>();
        if let Some(existing) = self.0.get(T::NAME) {
            assert_eq!(
                existing.type_id,
                type_id,
                "actor state name {:?} is used by {} and {}",
                T::NAME,
                existing.type_name,
                type_name
            );
            return;
        }
        self.0.insert(
            T::NAME,
            Codec {
                type_id,
                component,
                type_name,
                encode: |entity| entity.get::<T>().map(serde_json::to_value).transpose(),
                changed: |entity, last, now| {
                    entity
                        .get_change_ticks::<T>()
                        .is_some_and(|ticks| ticks.is_changed(last, now))
                },
                decode: |value| {
                    let value = serde_json::from_value::<T>(value)?;
                    Ok(Box::new(move |entity| {
                        entity.insert(value);
                    }))
                },
            },
        );
    }

    /// Reports whether any registered state component changed since a Bevy
    /// tick.
    pub fn changed_since(&self, entity: &EntityRef<'_>, last: Tick, now: Tick) -> bool {
        self.0
            .values()
            .any(|codec| (codec.changed)(entity, last, now))
    }

    /// Reports whether a registered component from the prior archetype is
    /// absent.
    pub fn has_removed_state(&self, entity: &EntityRef<'_>, prior: &Archetype) -> bool {
        prior.id() != entity.archetype().id()
            && self.0.values().any(|codec| {
                prior.contains(codec.component) && !entity.contains_id(codec.component)
            })
    }

    /// Serializes the actor's components together with preserved unknown
    /// fields.
    pub fn encode(&self, entity: &EntityRef<'_>) -> serde_json::Result<Map<String, Value>> {
        let mut fields = entity
            .get::<UnknownActorState>()
            .map(|state| state.0.clone())
            .unwrap_or_default();
        fields.retain(|name, _| !self.0.contains_key(name.as_str()));
        for (&name, codec) in &self.0 {
            if let Some(value) = (codec.encode)(entity)? {
                fields.insert(name.to_owned(), value);
            }
        }
        Ok(fields)
    }

    /// Decodes all saved fields that match registered state components.
    pub fn decode(
        &self,
        mut fields: Map<String, Value>,
        variety: PreparedActorVariety,
    ) -> serde_json::Result<PreparedActorState> {
        let mut inserts = Vec::new();
        for (&name, codec) in &self.0 {
            if let Some(value) = fields.remove(name) {
                inserts.push((codec.decode)(value)?);
            }
        }
        Ok(PreparedActorState {
            inserts,
            unknown: UnknownActorState(fields),
            variety,
        })
    }
}

/// Decoded state that can be applied to a newly spawned actor entity.
pub struct PreparedActorState {
    inserts: Vec<InsertState>,
    unknown: UnknownActorState,
    variety: PreparedActorVariety,
}

impl PreparedActorState {
    pub fn insert(self, entity: &mut EntityWorldMut<'_>) {
        self.variety.insert(entity);
        for insert in self.inserts {
            insert(entity);
        }
        entity.insert(self.unknown);
    }
}

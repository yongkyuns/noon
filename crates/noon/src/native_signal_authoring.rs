//! Canonical native-input declarations over shared semantic signal identity.
//!
//! These handles retain only their owning store and one `SemanticNodeId`.
//! Routing and effective values are lowered into the canonical `ExecutionSession`.

use crate::{AuthoringError, UnsupportedAuthoringOperation};
use std::{cell::RefCell, rc::Rc};

use noon_core::{
    NativeEventSource, NativeStateSource, SemanticMutationTransaction, SemanticNativeInputSource,
    SemanticNodeId, SemanticObjectProperty, SemanticSignalValue, SemanticStore, SemanticVec3,
};

use crate::{Mobject, Scene, ValueTracker};

#[derive(Clone, Debug)]
struct NativeSignalHandle {
    store: Rc<RefCell<SemanticStore>>,
    node: SemanticNodeId,
}

impl NativeSignalHandle {
    const fn node_id(&self) -> SemanticNodeId {
        self.node
    }

    fn is_in_store(&self, store: &Rc<RefCell<SemanticStore>>) -> bool {
        Rc::ptr_eq(&self.store, store)
    }

    fn require_store(&self, store: &Rc<RefCell<SemanticStore>>) -> Result<(), AuthoringError> {
        if !self.is_in_store(store) {
            return Err(AuthoringError::ForeignStore);
        }
        self.store
            .borrow()
            .semantic_signal_state(self.node)
            .map(|_| ())
            .map_err(AuthoringError::from)
    }
}

/// A Vec3-valued semantic input owned by one native state source.
#[derive(Clone, Debug)]
pub struct NativeVectorSignal(NativeSignalHandle);

impl NativeVectorSignal {
    pub const fn node_id(&self) -> SemanticNodeId {
        self.0.node_id()
    }

    pub fn is_in_store(&self, store: &Rc<RefCell<SemanticStore>>) -> bool {
        self.0.is_in_store(store)
    }
}

/// A bool-valued semantic input owned by one native state source.
#[derive(Clone, Debug)]
pub struct NativeBoolSignal(NativeSignalHandle);

impl NativeBoolSignal {
    pub const fn node_id(&self) -> SemanticNodeId {
        self.0.node_id()
    }

    pub fn is_in_store(&self, store: &Rc<RefCell<SemanticStore>>) -> bool {
        self.0.is_in_store(store)
    }
}

impl Scene {
    // Incremental publication supports scalar values and tracks, but cannot
    // install new input routes, derived expressions or property subscriptions.
    pub(crate) fn require_signal_setup(&self) -> Result<(), AuthoringError> {
        if self.running_execution().is_some() {
            return Err(UnsupportedAuthoringOperation::SignalAuthoringRequiresSetup.into());
        }
        Ok(())
    }

    pub fn pointer_position_signal(&mut self) -> Result<NativeVectorSignal, AuthoringError> {
        self.native_vector_signal(NativeStateSource::PointerPosition)
    }

    pub fn viewport_size_signal(&mut self) -> Result<NativeVectorSignal, AuthoringError> {
        self.native_vector_signal(NativeStateSource::ViewportSize)
    }

    pub fn wheel_delta_signal(&mut self) -> Result<NativeVectorSignal, AuthoringError> {
        self.native_vector_signal(NativeStateSource::WheelDelta)
    }

    pub fn key_state_signal(
        &mut self,
        code: impl Into<String>,
        initial: bool,
    ) -> Result<NativeBoolSignal, AuthoringError> {
        let code = nonempty_name("key code", code.into())?;
        self.native_bool_signal(NativeStateSource::Key { code }, initial)
    }

    pub fn control_signal(
        &mut self,
        name: impl Into<String>,
        initial: f64,
    ) -> Result<ValueTracker, AuthoringError> {
        let name = nonempty_name("control name", name.into())?;
        let (store, node) = self.native_signal(
            SemanticSignalValue::Scalar(initial),
            SemanticNativeInputSource::State(NativeStateSource::Control { name }),
        )?;
        Ok(ValueTracker::from_semantic_node(store, node))
    }

    /// Create a counter, initially zero, for presses of the given pointer button.
    pub fn pointer_down_events(&mut self, button: u8) -> Result<ValueTracker, AuthoringError> {
        let (store, node) = self.native_signal(
            SemanticSignalValue::Scalar(0.0),
            SemanticNativeInputSource::Event(NativeEventSource::PointerDown { button }),
        )?;
        Ok(ValueTracker::from_semantic_node(store, node))
    }

    /// Create a counter, initially zero, for the wheel events delivered by the host.
    pub fn wheel_events(&mut self) -> Result<ValueTracker, AuthoringError> {
        let (store, node) = self.native_signal(
            SemanticSignalValue::Scalar(0.0),
            SemanticNativeInputSource::Event(NativeEventSource::Wheel),
        )?;
        Ok(ValueTracker::from_semantic_node(store, node))
    }

    /// Create a counter, initially zero, for commits from the named host control.
    pub fn control_commit_events(
        &mut self,
        name: impl Into<String>,
    ) -> Result<ValueTracker, AuthoringError> {
        let name = nonempty_name("control name", name.into())?;
        let (store, node) = self.native_signal(
            SemanticSignalValue::Scalar(0.0),
            SemanticNativeInputSource::Event(NativeEventSource::ControlCommit { name }),
        )?;
        Ok(ValueTracker::from_semantic_node(store, node))
    }

    /// Bind a native vector input directly to authored translation semantics.
    pub fn bind_native_translation(
        &mut self,
        object: &Mobject,
        signal: &NativeVectorSignal,
    ) -> Result<(), AuthoringError> {
        self.require_object(object)?;
        signal.0.require_store(self.integration_store())?;
        self.bind_signal(
            object,
            signal.node_id(),
            SemanticObjectProperty::Translation,
        )
    }

    /// Bind a scalar input/event counter to rotation around the semantic z axis.
    pub fn bind_rotation(
        &mut self,
        object: &Mobject,
        signal: &ValueTracker,
    ) -> Result<(), AuthoringError> {
        signal.require_store(self.integration_store())?;
        self.require_object(object)?;
        self.bind_signal(object, signal.node_id(), SemanticObjectProperty::RotationZ)
    }

    /// Bind a scalar input to the object's composed opacity.
    pub fn bind_opacity(
        &mut self,
        object: &Mobject,
        signal: &ValueTracker,
    ) -> Result<(), AuthoringError> {
        signal.require_store(self.integration_store())?;
        self.require_object(object)?;
        self.bind_signal(
            object,
            signal.node_id(),
            SemanticObjectProperty::ObjectOpacity,
        )
    }

    /// Bind a native bool state to whether the object participates in rendering.
    pub fn bind_presence(
        &mut self,
        object: &Mobject,
        signal: &NativeBoolSignal,
    ) -> Result<(), AuthoringError> {
        signal.0.require_store(self.integration_store())?;
        self.require_object(object)?;
        self.bind_signal(object, signal.node_id(), SemanticObjectProperty::Presence)
    }

    fn native_vector_signal(
        &mut self,
        source: NativeStateSource,
    ) -> Result<NativeVectorSignal, AuthoringError> {
        let (store, node) = self.native_signal(
            SemanticSignalValue::Vec3(SemanticVec3::ZERO),
            SemanticNativeInputSource::State(source),
        )?;
        Ok(NativeVectorSignal(NativeSignalHandle { store, node }))
    }

    fn native_bool_signal(
        &mut self,
        source: NativeStateSource,
        initial: bool,
    ) -> Result<NativeBoolSignal, AuthoringError> {
        let (store, node) = self.native_signal(
            SemanticSignalValue::Bool(initial),
            SemanticNativeInputSource::State(source),
        )?;
        Ok(NativeBoolSignal(NativeSignalHandle { store, node }))
    }

    fn native_signal(
        &mut self,
        initial: SemanticSignalValue,
        source: SemanticNativeInputSource,
    ) -> Result<(Rc<RefCell<SemanticStore>>, SemanticNodeId), AuthoringError> {
        self.require_signal_setup()?;
        let store = Rc::clone(self.integration_store());
        let creation = noon_core::SemanticNodeCreation::native_input_signal(initial, source)
            .map_err(AuthoringError::from)?;
        let mut transaction = SemanticMutationTransaction::new();
        let pending = transaction.create_node(creation);
        transaction.scope_signal(self.root(), pending);
        let result = self.apply_semantic_transaction(transaction)?;
        let node = result
            .resolve(pending)
            .expect("committed native input resolves its transaction-local identity");
        Ok((store, node))
    }

    pub(crate) fn bind_signal(
        &mut self,
        object: &Mobject,
        signal: SemanticNodeId,
        property: SemanticObjectProperty,
    ) -> Result<(), AuthoringError> {
        self.require_signal_setup()?;
        self.integration_store()
            .borrow_mut()
            .bind_semantic_signal(signal, object.node_id(), property)
            .map(|_| ())
            .map_err(AuthoringError::from)
    }
}

fn nonempty_name(kind: &str, value: String) -> Result<String, AuthoringError> {
    if value.trim().is_empty() {
        Err(AuthoringError::EmptyInputName {
            kind: kind.to_owned(),
        })
    } else {
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use noon_core::{
        NativeEventOccurrence, NativeInputValue, ReactiveValue, SemanticNativeInputSource, Vec2,
    };

    use super::*;

    #[test]
    fn stale_scene_rejects_native_input_creation_without_allocating_a_signal() {
        let mut scene = Scene::new();
        scene
            .integration_store()
            .borrow_mut()
            .remove_node(scene.root())
            .unwrap();
        let before = {
            let store = scene.integration_store().borrow();
            (store.len(), store.scene_revision())
        };
        assert!(scene.control_signal("gain", 1.0).is_err());
        let store = scene.integration_store().borrow();
        assert_eq!((store.len(), store.scene_revision()), before);
    }

    #[test]
    fn running_scene_rejects_signal_topology_changes_without_invalidating_execution() {
        let mut scene = Scene::new();
        let square = scene.square(1.0).unwrap();
        scene.add(&square).unwrap();
        let tracker = scene.value_tracker(0.25).unwrap();
        let position = scene
            .position_from_tracker(
                &tracker,
                SemanticVec3::new(1.0, 0.0, 0.0),
                SemanticVec3::ZERO,
            )
            .unwrap();
        scene.bind_position(&square, &position).unwrap();
        let mut running = scene.into_execution().unwrap();
        let revision = running
            .scene()
            .integration_store()
            .borrow()
            .scene_revision();
        let publication = running.session().publication_context();
        let scene = running.scene_mut();

        use AuthoringError::Unsupported;
        use UnsupportedAuthoringOperation::SignalAuthoringRequiresSetup;
        assert!(matches!(
            scene.wheel_events(),
            Err(Unsupported(SignalAuthoringRequiresSetup))
        ));
        assert!(matches!(
            scene.position_from_tracker(&tracker, SemanticVec3::ZERO, SemanticVec3::ZERO),
            Err(Unsupported(SignalAuthoringRequiresSetup))
        ));
        assert!(matches!(
            scene.bind_opacity(&square, &tracker),
            Err(Unsupported(SignalAuthoringRequiresSetup))
        ));
        assert!(scene.play_value(&tracker, 1.0).run_time(1.0).is_err());
        assert_eq!(scene.time(), 0.0);
        assert_eq!(
            scene.integration_store().borrow().scene_revision(),
            revision
        );
        assert_eq!(scene.owned_execution().publication_context(), publication);

        scene.set_value(&tracker, 0.75).unwrap();
        assert_eq!(
            scene.effective(&square).unwrap().transform.translation,
            Vec2::new(0.75, 0.0)
        );
    }

    #[test]
    fn canonical_native_declarations_and_bindings_drive_one_execution_session() {
        let mut scene = Scene::new();
        let square = scene.square(0.9).unwrap();
        scene.add(&square).unwrap();

        let pointer = scene.pointer_position_signal().unwrap();
        scene.bind_native_translation(&square, &pointer).unwrap();
        let opacity = scene.control_signal("opacity", 1.0).unwrap();
        scene.bind_opacity(&square, &opacity).unwrap();
        let clicks = scene.pointer_down_events(0).unwrap();
        scene.bind_rotation(&square, &clicks).unwrap();

        let key = scene.key_state_signal("Space", false).unwrap();
        scene.bind_presence(&square, &key).unwrap();
        let viewport = scene.viewport_size_signal().unwrap();
        let wheel_delta = scene.wheel_delta_signal().unwrap();
        let wheel = scene.wheel_events().unwrap();
        let commit = scene.control_commit_events("opacity").unwrap();

        let store = scene.integration_store().borrow();
        assert_eq!(
            store
                .semantic_signal_state(key.node_id())
                .unwrap()
                .native_input(),
            Some(&SemanticNativeInputSource::State(NativeStateSource::Key {
                code: "Space".to_owned(),
            }))
        );
        for node in [viewport.node_id(), wheel_delta.node_id()] {
            assert!(store
                .semantic_signal_state(node)
                .unwrap()
                .native_input()
                .is_some());
        }
        for node in [wheel.node_id(), commit.node_id()] {
            assert!(store
                .semantic_signal_state(node)
                .unwrap()
                .native_input()
                .is_some());
        }
        drop(store);

        let mut session = scene.execution_session().unwrap();
        assert!(!session.frame().presences[0]);
        session
            .set_native_state_input(
                NativeStateSource::PointerPosition,
                NativeInputValue::Vec2(Vec2::new(1.5, -0.5)),
            )
            .unwrap();
        session
            .set_native_state_input(
                NativeStateSource::Control {
                    name: "opacity".to_owned(),
                },
                NativeInputValue::Scalar(0.4),
            )
            .unwrap();
        session
            .emit_native_event(NativeEventOccurrence::new(
                0,
                NativeEventSource::PointerDown { button: 0 },
            ))
            .unwrap();
        session
            .set_native_state_input(
                NativeStateSource::Key {
                    code: "Space".to_owned(),
                },
                NativeInputValue::Bool(true),
            )
            .unwrap();

        let frame = &session.frame().objects[0];
        assert_eq!(frame.transform.translation, Vec2::new(1.5, -0.5));
        assert_eq!(frame.transform.rotation, 1.0);
        assert_eq!(frame.style.opacity, 0.4);
        assert!(session.frame().presences[0]);
        assert_eq!(
            session.effective_signal_value(pointer.node_id()),
            Some(&ReactiveValue::Vec2(Vec2::new(1.5, -0.5)))
        );
    }

    #[test]
    fn invalid_names_and_foreign_handles_fail_before_semantic_mutation() {
        let mut scene = Scene::new();
        let before = scene.integration_store().borrow().slot_capacity();
        assert!(scene.key_state_signal(" ", false).is_err());
        assert!(scene.control_signal("", 1.0).is_err());
        assert!(scene.control_commit_events("\t").is_err());
        assert_eq!(scene.integration_store().borrow().slot_capacity(), before);

        let mut foreign = Scene::new();
        let object = foreign.square(1.0).unwrap();
        foreign.add(&object).unwrap();
        let pointer = scene.pointer_position_signal().unwrap();
        assert!(foreign.bind_native_translation(&object, &pointer).is_err());
        assert!(foreign
            .integration_store()
            .borrow()
            .semantic_object_signal_bindings(object.node_id())
            .unwrap()
            .is_empty());
    }

    #[test]
    fn native_owned_scalar_reuses_tracker_handle_and_rejects_timeline_ownership() {
        let mut scene = Scene::new();
        let control = scene.control_signal("opacity", 1.0).unwrap();
        assert!(scene.set_value(&control, 0.5).is_err());
        assert!(scene.play_value(&control, 0.5).run_time(1.0).is_err());
        assert_eq!(scene.time(), 0.0);
    }
}

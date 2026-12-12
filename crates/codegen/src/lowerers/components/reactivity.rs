use std::collections::HashMap;

use common::{Span, Spanned, pool::PoolId};
use petgraph::visit::EdgeRef;
use slynx_hir::{
    ComponentMemberDeclaration, DeclarationId, FileId, HirComponentDeclaration, HirExpression,
    HirExpressionKind, VariableId,
    reactive_graph::{ChildIndex, DagNode, ReactiveGraphNodeId},
    term::TermId,
};
use slynx_ir::{IRPointer, IRTypeId, SlynxIR};

use crate::{CodegenError, CodegenErrorKind, LoweringState, lowerers::functions::FunctionContext};

/// A fully resolved reactive binding ready to be lowered into an IR `Bind` instruction.
///
/// Each bind connects one source property/input on the parent component to one
/// property field on one child component instance. When the source changes at
/// runtime, the runtime applies `modifier` (if any) to compute the new value,
/// writes it to the target child field, and invokes `callbacks`.
#[derive(Debug, Clone)]
pub(crate) struct PreparedReactiveBind {
    /// IR field index of the source property/input on the parent component.
    pub source_prop_ir_index: u16,
    /// Index of the target child instance within the parent component.
    pub child_index: u16,
    /// IR field index of the target property on the child component type.
    pub child_field_ir_index: u16,
    /// Optional function that computes the bound value from `&ParentComponent`.
    ///
    /// `None` means the source value is forwarded directly (a simple identifier
    /// binding like `child.prop: source_prop`).
    pub modifier: Option<IRPointer<slynx_ir::Function, 1>>,
    /// Property callbacks to invoke after the target field is updated.
    pub callbacks: Vec<IRPointer<slynx_ir::Function, 1>>,
}

/// Identifies the target child field that a modifier function is generated for.
#[derive(Debug, Clone, Copy)]
pub(crate) struct BindTarget {
    child: usize,
    field: usize,
}

/// Precomputed details about a component's child instances, used while building
/// reactive bindings.
pub struct ComponentChildrenDetails {
    /// Mapping from `(child_index, property_index)` to the expression assigned to
    /// that child property in the component literal.
    ///
    /// Keyed by the actual HIR property index (not by insertion order), because
    /// component expressions may omit properties and do not guarantee ordering.
    pub field_mapping: HashMap<(ChildIndex, usize), Spanned<PoolId<HirExpression>>>,
    /// The component type term of each child, in child order.
    pub children_types: Vec<TermId>,
}

impl<'a> LoweringState<'a> {
    /// Collects the direct source properties/inputs that `node` depends on.
    ///
    /// For a view node, dependencies are expanded transitively until concrete
    /// `Property`/`Input` nodes are found (views have no runtime storage of their own).
    ///
    /// The returned indices are sorted and deduplicated.
    fn get_incoming_bindings(
        graph: &slynx_hir::reactive_graph::ReactiveGraph,
        node: petgraph::prelude::NodeIndex<u32>,
    ) -> Vec<ReactiveGraphNodeId> {
        let mut triggers: Vec<ReactiveGraphNodeId> = Vec::new();

        for edge in graph
            .graph
            .edges_directed(node, petgraph::Direction::Incoming)
        {
            match graph.graph[edge.source()] {
                DagNode::Property { index } | DagNode::Input { index } => triggers.push(index),
                DagNode::View { index } => {
                    Self::expand_view_sources(graph, index, &mut triggers);
                }
                _ => {}
            }
        }

        triggers.sort();
        triggers.dedup();
        triggers
    }

    /// Expands a view into the concrete property/input sources it depends on.
    ///
    /// Views are computed values, so a binding that depends on a view must
    /// actually react when any of the view's underlying properties/inputs change.
    /// This walks incoming edges recursively and appends every discovered
    /// `Property`/`Input` index to `output`.
    fn expand_view_sources(
        graph: &slynx_hir::reactive_graph::ReactiveGraph,
        view_index: ReactiveGraphNodeId,
        output: &mut Vec<ReactiveGraphNodeId>,
    ) {
        let Some(view_node) = graph
            .graph
            .node_indices()
            .find(|n| matches!(graph.graph[*n], DagNode::View { index } if index == view_index))
        else {
            return;
        };

        for edge in graph
            .graph
            .edges_directed(view_node, petgraph::Direction::Incoming)
        {
            match graph.graph[edge.source()] {
                DagNode::Property { index } | DagNode::Input { index } => output.push(index),
                DagNode::View { index } => Self::expand_view_sources(graph, index, output),
                _ => {}
            }
        }
    }

    /// Builds a lookup of child field expressions and child component types.
    ///
    /// For a component like:
    /// ```slx
    /// component MyLife {
    ///   Studying { time: 24/7 }
    ///   Gaming { time: 0/7, skills: SkillLevel.BadAsf }
    /// }
    /// ```
    /// this records, per `(child index, property index)`, the expression assigned
    /// to that field, and records each child's component type.
    pub(crate) fn get_details_of_children(
        &self,
        properties: &[ComponentMemberDeclaration],
    ) -> ComponentChildrenDetails {
        let mut field_mapping: HashMap<(ChildIndex, usize), Spanned<PoolId<HirExpression>>> =
            HashMap::new();
        let mut children_types = Vec::new();

        for (child_index, child_decl) in properties
            .iter()
            .filter_map(|member| match member {
                ComponentMemberDeclaration::Child(child) => Some(child),
                _ => None,
            })
            .enumerate()
        {
            let component_expr = &self.hir.store.component_expressions[child_decl.data];

            for property in &component_expr.properties {
                field_mapping.insert((child_index, property.index()), *property.expr());
            }

            children_types.push(component_expr.name);
        }

        ComponentChildrenDetails {
            field_mapping,
            children_types,
        }
    }

    /// Returns `true` when a child-field expression is just a direct reference to
    /// the single triggering component property/input.
    ///
    /// Example: `Child { value: count }` where `count` is the only trigger.
    ///
    /// In this case no modifier function is needed: the runtime can forward the
    /// source value directly to the child field.
    fn is_simple_forward_binding(
        &self,
        expr: Spanned<PoolId<HirExpression>>,
        triggers: &[ReactiveGraphNodeId],
    ) -> bool {
        triggers.len() == 1
            && matches!(
                self.hir[expr.data].kind,
                HirExpressionKind::Identifier(var)
                    if var.is_component() && var.index as usize == triggers[0]
            )
    }

    /// Collects the lowered callback functions attached to a child component property.
    ///
    /// Falls back to matching by component nominal identity when the expression's
    /// type term differs from the term used during callback registration.
    fn collect_child_callbacks(
        &self,
        child_term: Option<TermId>,
        field: usize,
    ) -> Vec<IRPointer<slynx_ir::Function, 1>> {
        let Some(child_term) = child_term else {
            return Vec::new();
        };

        let callbacks = self
            .hir
            .types
            .callbacks
            .property_callbacks_of(child_term, field);
        let callbacks = if callbacks.is_empty() {
            let comp_data = self
                .hir
                .view(child_term)
                .nominal()
                .is_component()
                .map(|c| c.data());
            if let Some(comp_data) = comp_data {
                let comp_owner = self.hir.types.get_component_owner(comp_data);
                let comp_name = self.hir.types.get_component_name(comp_data);
                self.hir
                    .types
                    .callbacks
                    .property_callbacks_of_matching(field, |term| {
                        self.hir
                            .view(term)
                            .nominal()
                            .is_component()
                            .is_some_and(|c| {
                                let d = c.data();
                                d == comp_data
                                    || (self.hir.types.get_component_owner(d) == comp_owner
                                        && self.hir.types.get_component_name(d) == comp_name)
                            })
                    })
            } else {
                callbacks
            }
        } else {
            callbacks
        };

        callbacks
            .iter()
            .filter_map(|callback| self.functions.get(&callback.function).copied())
            .collect()
    }

    /// Returns the expression assigned to a child's field, if present.
    fn child_field_expression(
        details: &ComponentChildrenDetails,
        child: ChildIndex,
        field: usize,
    ) -> Option<Spanned<PoolId<HirExpression>>> {
        details.field_mapping.get(&(child, field)).copied()
    }

    /// Builds the reactive bind instructions for a component.
    ///
    /// It inspects the component's reactive graph for `ChildField` nodes, resolves
    /// which parent properties/inputs trigger each node, and emits one
    /// [`PreparedReactiveBind`] per `(trigger, child field)` pair.
    ///
    /// Non-simple expressions get a modifier function that recomputes the child
    /// field value from the parent component state. Simple identifier forwards do
    /// not need a modifier.
    pub(crate) fn prepare_reactive_binds(
        &mut self,
        id: DeclarationId<HirComponentDeclaration>,
        props: &[ComponentMemberDeclaration],
        ir: &mut SlynxIR,
        file: FileId,
        span: Span,
        view_funcs: &HashMap<usize, IRPointer<slynx_ir::Function, 1>>,
    ) -> Result<Vec<PreparedReactiveBind>, CodegenError> {
        let Some(graph) = self.hir.component_graphs.get(&id) else {
            return Ok(Vec::new());
        };

        let details = self.get_details_of_children(props);

        // Cache generated modifier functions by target child field so we never emit
        // duplicate modifier functions for the same `(child, field)`.
        let mut update_funcs: HashMap<(usize, usize), IRPointer<slynx_ir::Function, 1>> =
            HashMap::new();
        let mut prepared: Vec<PreparedReactiveBind> = Vec::new();

        for node in graph.graph.node_indices() {
            let DagNode::ChildField { child, field } = graph.graph[node] else {
                continue;
            };

            let Some(expr) = Self::child_field_expression(&details, child, field) else {
                continue;
            };

            let triggers = Self::get_incoming_bindings(&graph, node);
            if triggers.is_empty() {
                continue;
            }

            let child_term = details.children_types.get(child).copied();
            let child_decl_term = child_term.and_then(|term| {
                self.find_component_id(term)
                    .map(|id| self.hir.get_file(id.owner).declarations.components[id.term].ty)
            });
            let child_props = child_term
                .map(|term| self.find_component_props(term))
                .unwrap_or_default();
            let child_field_ir_index = self.ir_field_index(&child_props, field).unwrap_or(field);

            let modifier = if self.is_simple_forward_binding(expr, &triggers) {
                None
            } else {
                let key = (child, field);
                if let std::collections::hash_map::Entry::Vacant(e) = update_funcs.entry(key) {
                    let update_func = self.generate_update_function(
                        id,
                        props,
                        expr,
                        span,
                        ir,
                        file,
                        view_funcs,
                        BindTarget { child, field },
                    )?;
                    e.insert(update_func);
                }
                Some(update_funcs[&key])
            };

            // Use the canonical declaration term for callback lookup; the
            // expression's type term can differ from the declaration term.
            let callbacks = self.collect_child_callbacks(child_decl_term.or(child_term), field);

            for trigger in triggers {
                let Some(source_prop_ir_index) = self.ir_field_index(props, trigger) else {
                    continue;
                };

                prepared.push(PreparedReactiveBind {
                    source_prop_ir_index: source_prop_ir_index as u16,
                    child_index: child as u16,
                    child_field_ir_index: child_field_ir_index as u16,
                    modifier,
                    callbacks: callbacks.clone(),
                });
            }
        }

        Ok(prepared)
    }

    /// Generates a modifier function for a non-simple reactive binding.
    ///
    /// The generated function has signature `fn(&ParentComponent) -> FieldType` and
    /// recomputes the target child field expression from the current parent state
    /// (properties/inputs and derived views).
    ///
    /// `child` and `field` are included in the name to keep modifier function names
    /// unique within a component when multiple child fields need modifiers.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn generate_update_function(
        &mut self,
        id: DeclarationId<HirComponentDeclaration>,
        props: &[ComponentMemberDeclaration],
        expr: Spanned<PoolId<HirExpression>>,
        span: Span,
        ir: &mut SlynxIR,
        file: FileId,
        view_funcs: &HashMap<usize, IRPointer<slynx_ir::Function, 1>>,
        target: BindTarget,
    ) -> Result<IRPointer<slynx_ir::Function, 1>, CodegenError> {
        let decl = &self.hir.get_file(id.owner).declarations.components[id.term];
        let comp_name = self.hir.get_name(decl.name);
        let comp_ir_ty = self
            .types
            .get_mapped_type(&decl.ty)
            .ok_or(CodegenError::new(
                CodegenErrorKind::IRTypeNotRecognized(decl.ty),
                span,
                file,
            ))?;
        let ret_ty =
            self.types
                .get_or_create_ir_type(self.hir[expr.data].ty.term, span, ir, file)?;
        let ptr_ty = ir.types.pointer_type(comp_ir_ty);

        let mut view_ir_types: HashMap<usize, IRTypeId> = HashMap::new();
        for prop in props {
            if let ComponentMemberDeclaration::View {
                index: vidx, rhs, ..
            } = prop
            {
                let view_ty_term = self.hir[rhs.data].ty.term;
                let view_ty = self
                    .types
                    .get_or_create_ir_type(view_ty_term, span, ir, file)?;
                view_ir_types.insert(*vidx, view_ty);
            }
        }

        let func_ptr = ir.create_function(
            &format!("{comp_name}_bind_c{}_f{}", target.child, target.field),
            false,
        );
        let mut ctx = FunctionContext::new(ir.build_function(func_ptr), file);
        let entry = ctx.create_label("entry");
        ctx.block(entry)?;
        let arg_values = ctx.set_function_type(vec![ptr_ty], ret_ty).to_vec();
        let self_ptr = arg_values[0];

        // Bind parent properties/inputs and views into the modifier function scope
        // so the expression can reference component state.
        for prop in props {
            match prop {
                ComponentMemberDeclaration::Property { index, .. }
                | ComponentMemberDeclaration::Input { index, .. } => {
                    if let Some(ir_idx) = self.ir_field_index(props, *index) {
                        let var_id = VariableId::component(id, *index as u16);
                        let val = ctx.get_field(self_ptr, ir_idx as u16);
                        ctx.add_variable(var_id, val);
                    }
                }
                ComponentMemberDeclaration::View { index: vidx, .. } => {
                    if let Some(view_func) = view_funcs.get(vidx)
                        && let Some(view_ty) = view_ir_types.get(vidx)
                    {
                        let var_id = VariableId::component(id, *vidx as u16);
                        let val = ctx.call(*view_func, &[self_ptr], *view_ty);
                        ctx.add_variable(var_id, val);
                    }
                }
                _ => {}
            }
        }

        let val = self.lower_expression(expr, &mut ctx)?;
        ctx.ret(val);
        ctx.finish();
        Ok(func_ptr)
    }
}

use common::{
    Span, Spanned,
    pool::{DedupPoolId, PoolId},
};
use either::Either;
use module_loader::ASTType;
use slynx_parser::{ASTExpression, Type};

use crate::{
    DeclarationId, DescriptorId, ExpressionBuilder, ExpressionDescriptor, HIRError, HirExpression,
    HirExtendDeclaration, HirFunctionDeclaration, HirQueueBuilder, InterfaceType, Owned, Result,
    SymbolPointer,
    error::MissingFeature,
    field_access::FieldAccessDescriptor,
    resolution::types::{
        FindBoundedMethodDescriptor, FindInherentMethodDescriptor, FindInterfaceMethodDescriptor,
        TypeMethodResolution,
    },
    term::{TermId, TermNode},
};

pub enum MethodSource {
    Inherent,
    Interface {
        id: DedupPoolId<InterfaceType>,
        implementor: DedupPoolId<HirExtendDeclaration>,
    },
}
pub struct ResolvedMethod {
    pub target: DeclarationId<HirFunctionDeclaration>,
    pub source: MethodSource,
}

pub enum AccessParentCategory {
    TypeAccess {
        ast_type: ASTType,
        span: Span,
    },
    ///Represents an normal access field, where the given expression is the parent
    NormalAccess(Spanned<PoolId<HirExpression>>),
}

pub enum TypeAccessCategory {
    ///Represents an enum variant access. More specifically for some that does not contain a payload.
    EnumVariant(usize),
    EnumPayloadVariant {
        ///Since this is the same as a function call, this can include generics and is passed the type name instead
        payload_name: Spanned<DedupPoolId<Type>>,
        variant_id: usize,
        args: Vec<Spanned<DedupPoolId<ASTExpression>>>,
    },
    MethodReference {
        target: DeclarationId<HirFunctionDeclaration>,
    },
    StaticMethodCall {
        target: DeclarationId<HirFunctionDeclaration>,
        name: Spanned<DedupPoolId<Type>>,
        args: Vec<Spanned<DedupPoolId<ASTExpression>>>,
    },
    Intermediate {
        inner_parent: Spanned<DedupPoolId<ASTExpression>>,
        inner_field: Spanned<DedupPoolId<ASTExpression>>,
    },
}

pub enum FieldAccessCategory {
    Field(SymbolPointer),
    Intermediate {
        inner_parent: Spanned<DedupPoolId<ASTExpression>>,
        inner_field: Spanned<DedupPoolId<ASTExpression>>,
    },
    Method {
        target: DeclarationId<HirFunctionDeclaration>,
        name: Spanned<DedupPoolId<Type>>,
        args: Vec<Spanned<DedupPoolId<ASTExpression>>>,
    },
}

impl ExpressionBuilder {
    pub fn resolve_access_field_category(
        &mut self,
        queue: &HirQueueBuilder,
        descriptor: &FieldAccessDescriptor,
    ) -> Result<AccessParentCategory> {
        match &descriptor.parent {
            Either::Left(parent)
                if let ASTExpression::Identifier(ident) = queue.get_expr(parent.data)
                    && let Some(ast_type) = queue.lowerer.lookup.find_type(self.file(), *ident) =>
            {
                Ok(AccessParentCategory::TypeAccess {
                    ast_type,
                    span: parent.span,
                })
            }
            Either::Left(parent) => {
                let parent = self.build_expression(
                    queue,
                    ExpressionDescriptor {
                        target: *parent,
                        expected: descriptor.expected,
                        context: descriptor.context,
                    },
                )?;
                Ok(AccessParentCategory::NormalAccess(parent))
            }

            Either::Right(parent) => Ok(AccessParentCategory::NormalAccess(*parent)),
        }
    }

    ///Finds the category of the type access. The given `child` is the child expression being checked, and the given `ty` is the type being accessed. For example Struct.thing() this represents `ty` = ´Struct`, and `child` = `thing()`
    pub fn resolve_type_access_category(
        &mut self,
        queue: &HirQueueBuilder,
        child: Spanned<DedupPoolId<ASTExpression>>,
        ty: Owned<TermId>,
        span: Span,
    ) -> Result<TypeAccessCategory> {
        let node = queue.hir.view(ty.term).nominal().raw().node();
        match queue.get_expr(child.data) {
            ASTExpression::FieldAccess {
                parent: inner_parent,
                field: inner_field,
            } => Ok(TypeAccessCategory::Intermediate {
                inner_parent: *inner_parent,
                inner_field: *inner_field,
            }),
            ASTExpression::Identifier(name)
                if let TermNode::Data(DescriptorId::Enum(e)) = node
                    && let Some(variant_id) = queue.hir.view(*e).find_variant(*name) =>
            {
                let enum_viewer = queue.hir.view(*e);
                let raw_variant = &enum_viewer.variants()[variant_id];
                if raw_variant.payload.is_empty() {
                    Ok(TypeAccessCategory::EnumVariant(variant_id))
                } else {
                    Err(HIRError::invalid_funcall_arg_length(
                        self.file(),
                        *name,
                        raw_variant.payload.len(),
                        0,
                        span,
                    ))
                }
            }
            ASTExpression::Identifier(name) => {
                if let Some(method) = self.find_inherent_method_of(
                    queue,
                    FindInherentMethodDescriptor {
                        ty,
                        name: *name,
                        span,
                    },
                )? {
                    Ok(TypeAccessCategory::MethodReference {
                        target: method.data,
                    })
                } else {
                    Err(HIRError::unimplemented(
                        self.file(),
                        MissingFeature::AssociatedValues,
                        span,
                    ))
                }
            }

            ASTExpression::FunctionCall {
                name,
                args: arguments,
            } if let TermNode::Data(DescriptorId::Enum(e)) = node
                && let Some((id, variant_type)) = queue
                    .hir
                    .view(*e)
                    .variants()
                    .iter()
                    .enumerate()
                    .find(|(_, variant)| variant.name == queue.type_name(name.data))
                && !variant_type.payload.is_empty() =>
            {
                Ok(TypeAccessCategory::EnumPayloadVariant {
                    variant_id: id,
                    payload_name: *name,
                    args: arguments.to_vec(),
                })
            }

            ASTExpression::FunctionCall { name, args }
                if let Some(method) = self.find_inherent_method_of(
                    queue,
                    FindInherentMethodDescriptor {
                        ty,
                        name: queue.type_name(**name),
                        span,
                    },
                )? =>
            {
                let name = *name;
                Ok(TypeAccessCategory::StaticMethodCall {
                    name,
                    target: method.data,
                    args: args.to_vec(),
                })
            }

            _ => Err(HIRError::invalid_type_access(self.file(), span)),
        }
    }

    pub fn resolve_field_access_category(
        &mut self,
        queue: &HirQueueBuilder,
        parent: Spanned<PoolId<HirExpression>>,
        child: Spanned<DedupPoolId<ASTExpression>>,
        span: Span,
    ) -> Result<FieldAccessCategory> {
        let category = match queue.get_expr(child.data) {
            ASTExpression::FieldAccess {
                parent: inner_parent,
                field: inner_field,
            } => FieldAccessCategory::Intermediate {
                inner_parent: *inner_parent,
                inner_field: *inner_field,
            },
            ASTExpression::Identifier(field_name) => FieldAccessCategory::Field(*field_name),
            ASTExpression::FunctionCall { name, args } => {
                let name_sym = queue.type_name(name.data);
                let parent_type_view = queue.hir.view(queue.hir[parent.data].ty);
                let parent_ty = parent_type_view.inner_type().nominal();

                // Methods are keyed by their owning type, so one lookup covers
                // structs, enums and components alike. A miss means the method
                // has not been materialized yet; `find_inherent_method_of`
                // creates and registers it.
                let inherent = match queue.hir.types.method_of(parent_ty.data, name_sym) {
                    Some(id) => Some(id),
                    None => self.find_inherent_method_of(
                        queue,
                        FindInherentMethodDescriptor {
                            ty: parent_type_view.data,
                            name: name_sym,
                            span,
                        },
                    )?,
                };

                let func_id = match inherent {
                    // A method is visible when it is `pub`, or when the call
                    // site sits in the file that declared it.
                    Some(method) if method.is_visible(self.file()) => method.data,
                    Some(_) => {
                        return Err(HIRError::not_visible_method(self.file(), name_sym, span));
                    }
                    None => {
                        let parent_view = queue.hir.view(parent.data);

                        let concrete_self = parent_view.ty_viewer().dereference().data();
                        let descriptor = FindInterfaceMethodDescriptor {
                            ty: Owned {
                                owner: parent_view.ty().owner,
                                term: concrete_self,
                            },

                            name: name_sym,
                            span,
                        };
                        match self.find_interface_method_of(queue, descriptor)? {
                            Some(TypeMethodResolution::Interface { method, .. }) => method,
                            Some(TypeMethodResolution::Inherent(method))
                            | Some(TypeMethodResolution::Static(method)) => method,
                            None => {
                                // A generic receiver has no concrete type yet,
                                // so the call is discharged through the
                                // interfaces its parameter is bounded by.
                                let bounded = match queue
                                    .hir
                                    .view(parent.data)
                                    .ty_viewer()
                                    .dereference()
                                    .is_generic()
                                {
                                    Some(generic) => self.find_bounded_method_of(
                                        queue,
                                        FindBoundedMethodDescriptor {
                                            parameter: generic.index,
                                            name: name_sym,
                                        },
                                    )?,
                                    None => None,
                                };
                                match bounded {
                                    Some(method) => method,
                                    None => {
                                        return Err(HIRError::method_not_found(
                                            self.file(),
                                            name_sym,
                                            concrete_self,
                                            span,
                                        ));
                                    }
                                }
                            }
                        }
                    }
                };

                FieldAccessCategory::Method {
                    target: func_id,
                    name: *name,
                    args: args.to_vec(),
                }
            }
            _ => return Err(HIRError::invalid_field_access(self.file(), span)),
        };
        Ok(category)
    }
}

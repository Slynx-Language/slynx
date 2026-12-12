use common::{Operator, Span, Spanned, pool::PoolId};
use slynx_hir::{
    ComponentPropertyKind, DeclarationId, HirCallbackInvocation, HirExpression, HirExpressionKind,
    HirFunctionDeclaration, HirStatement, SymbolPointer, ownership::ExpressionUse, term::TermId,
};
use slynx_ir::{IRPointer, IRStorage, IRType, IRTypeId, Label, Opcode, Operand, Value};
use smallvec::{SmallVec, smallvec};

use crate::{
    CodegenError, CodegenErrorKind,
    lowerers::{LoweringState, StaticStorage, functions::FunctionContext},
};
pub struct LowerCallWithCallbackDescriptor<'a> {
    pub component: Spanned<PoolId<HirExpression>>,
    pub property_index: usize,
    pub method: DeclarationId<HirFunctionDeclaration>,
    pub args: &'a [Spanned<PoolId<HirExpression>>],
    pub callbacks: &'a [HirCallbackInvocation],
    pub span: Span,
}

pub struct LowerCallbackCall<'a> {
    pub callback: &'a HirCallbackInvocation,
    pub component: Spanned<PoolId<HirExpression>>,
    pub component_value: Value,
    pub explicit_values: &'a [Value],
    pub result: Option<Value>,
    pub span: Span,
}

impl<'a> LoweringState<'a> {
    fn lower_enum(
        &mut self,
        context: &mut FunctionContext,
        ty: TermId,
        variant: usize,
        args: &[Spanned<PoolId<HirExpression>>],
        span: Span,
    ) -> Result<Value, CodegenError> {
        let deref = self.hir.view(ty).nominal();
        let key = deref.data();
        let enum_view = deref.is_enum().ok_or(CodegenError::new(
            CodegenErrorKind::NotAnEnum(key),
            span,
            context.file(),
        ))?;
        //fix: update enum view to contain the type representation, so it can be used instead of raw sint32
        let variant_info = enum_view.variants().get(variant).ok_or(CodegenError::new(
            CodegenErrorKind::InvalidVariantIndex(key, variant),
            span,
            context.file(),
        ))?;

        let layout = self.types.enum_layout(&key, span, context.file())?.clone();

        let int_type = context.ir().types.int_type(32);
        let tag = context.emit_const(Operand::Int(variant_info.discriminant as i64), int_type);

        let mut operands = Vec::with_capacity(2);
        operands.push(tag);

        if let Some(union_ty) = layout.union_type {
            let payload_struct = layout
                .variant_payload
                .get(variant)
                .copied()
                .flatten()
                .ok_or(CodegenError::new(
                    CodegenErrorKind::MissingEnumPayload(key),
                    span,
                    context.file(),
                ))?;
            let args = args
                .iter()
                .map(|arg| self.lower_expression(*arg, context))
                .collect::<Result<Vec<_>, _>>()?;
            let payload = context.struct_literal(payload_struct, &args);
            let union_value = context.struct_literal(union_ty, std::slice::from_ref(&payload));
            operands.push(union_value);
        }

        Ok(context.struct_literal(layout.type_id, &operands))
    }

    fn lower_if_branch(
        &mut self,
        branch: &[Spanned<PoolId<HirStatement>>],
        end_label: IRPointer<Label, 1>,
        ctx: &mut FunctionContext,
    ) -> Result<Option<IRTypeId>, CodegenError> {
        for (idx, statement) in branch.iter().enumerate() {
            if idx == branch.len() - 1
                && let HirStatement::Expression { expr } = &self.hir[statement.data]
            {
                let value = self.lower_expression(*expr, ctx)?;
                let value_type = ctx.value_type(value);

                if ctx.ir().get(end_label).arguments().is_empty() {
                    ctx.ir().get_mut(end_label).add_argument(value_type);
                }

                ctx.branch(end_label, &[value]);
                return Ok(Some(value_type));
            }
            if self.lower_statement(*statement, ctx)?.is_some() {
                return Ok(None);
            }
        }

        ctx.branch(end_label, &[]);
        Ok(None)
    }

    fn lower_tuple_expression(
        &mut self,
        vector: &[Spanned<PoolId<HirExpression>>],
        ctx: &mut FunctionContext,
    ) -> Result<Value, CodegenError> {
        let values: Vec<Value> = vector
            .iter()
            .map(|e| self.lower_expression(*e, ctx))
            .collect::<Result<Vec<_>, _>>()?;
        let mut element_types = Vec::with_capacity(values.len());
        for &v in &values {
            element_types.push(ctx.value_type(v));
        }
        let ty = ctx.ir().types.create_or_get_tuple(element_types);
        Ok(ctx.struct_literal(ty, &values))
    }

    fn lower_function_call(
        &mut self,
        name: DeclarationId<HirFunctionDeclaration>,
        args: &[Spanned<PoolId<HirExpression>>],
        ctx: &mut FunctionContext,
    ) -> Result<Value, CodegenError> {
        let func = self.functions[&name];
        let ret_ty = {
            let ty = ctx.ir().get(func).ty();
            let IRType::Function(fid) = ctx.ir().types.get_type(ty) else {
                unreachable!()
            };
            let fid = *fid;
            ctx.ir().types.get_function_type(fid).get_return_type()
        };
        let mut arg_values = Vec::with_capacity(args.len());
        for arg in args {
            let value = self.lower_expression(*arg, ctx)?;
            arg_values.push(value);
        }
        if ctx.ir().get(func).is_external()
            && let Some((first, rest)) = arg_values.split_first()
        {
            let return_type = ctx.ir().get_view(func).get_return_type();
            let func_name = ctx.ir().get_view(func).name();
            Ok(ctx.dyn_method_call(*first, func_name, rest, return_type))
        } else {
            Ok(ctx.call(func, &arg_values, ret_ty))
        }
    }

    fn ir_function_return_type(
        &self,
        func: IRPointer<slynx_ir::Function, 1>,
        ctx: &mut FunctionContext,
    ) -> IRTypeId {
        let ty = ctx.ir().get(func).ty();
        let IRType::Function(fid) = ctx.ir().types.get_type(ty) else {
            unreachable!()
        };
        let fid = *fid;
        ctx.ir().types.get_function_type(fid).get_return_type()
    }

    fn callback_receiver(
        &mut self,
        callback: &HirCallbackInvocation,
        component: Spanned<PoolId<HirExpression>>,
        component_value: Value,
        span: Span,
        ctx: &mut FunctionContext,
    ) -> Result<Value, CodegenError> {
        let expected = self
            .hir
            .view(callback.function)
            .get_argument_type(0)
            .expect("callback functions always have a receiver argument");
        let actual = self.hir[component.data].ty.term;
        if actual == expected || self.hir.view(actual).is_ref() {
            return Ok(component_value);
        }
        let file = ctx.file();
        let ty = self
            .types
            .get_or_create_ir_type(expected, span, ctx.ir(), file)?;
        Ok(ctx.emit(Opcode::Ref, smallvec![component_value], ty))
    }

    fn lower_callback_call(
        &mut self,
        LowerCallbackCall {
            callback,
            component,
            component_value,
            explicit_values,
            result,
            span,
        }: LowerCallbackCall,

        ctx: &mut FunctionContext,
    ) -> Result<(), CodegenError> {
        let receiver = self.callback_receiver(callback, component, component_value, span, ctx)?;
        let mut args = Vec::with_capacity(1 + callback.mapping.len());
        args.push(receiver);
        for mapped in &callback.mapping {
            let value = match mapped {
                slynx_hir::CallbackArgument::MethodArgument(index) => explicit_values
                    .get(*index as usize)
                    .copied()
                    .expect("callback mapping index must refer to a method argument"),
                slynx_hir::CallbackArgument::MethodReturn => result.expect(
                    "after callbacks are only emitted after the instrumented method returns",
                ),
            };
            args.push(value);
        }
        let func = self.functions[&callback.function];
        let ret_ty = self.ir_function_return_type(func, ctx);
        ctx.call(func, &args, ret_ty);
        Ok(())
    }

    fn lower_call_with_callbacks(
        &mut self,
        LowerCallWithCallbackDescriptor {
            component,
            property_index,
            method,
            args,
            callbacks,
            span,
        }: LowerCallWithCallbackDescriptor,
        ctx: &mut FunctionContext,
    ) -> Result<Value, CodegenError> {
        let component_value = self.lower_expression(component, ctx)?;
        let property_value = ctx.get_field(component_value, property_index as u16);

        let receiver = if let Some(receiver_ty) = self.hir.view(method).get_argument_type(0)
            && let slynx_hir::term::TermNode::Ref { .. } = self.hir.view(receiver_ty).raw().node()
        {
            let file = ctx.file();
            let ty = self
                .types
                .get_or_create_ir_type(receiver_ty, span, ctx.ir(), file)?;
            ctx.emit(Opcode::Ref, smallvec![property_value], ty)
        } else {
            property_value
        };

        let mut explicit_values = Vec::with_capacity(args.len());
        for arg in args {
            explicit_values.push(self.lower_expression(*arg, ctx)?);
        }

        for callback in callbacks
            .iter()
            .filter(|callback| callback.order == slynx_hir::CallbackOrder::Before)
        {
            self.lower_callback_call(
                LowerCallbackCall {
                    callback,
                    component,
                    component_value,
                    explicit_values: &explicit_values,
                    result: None,
                    span,
                },
                ctx,
            )?;
        }

        let func = self.functions[&method];
        let ret_ty = self.ir_function_return_type(func, ctx);
        let mut method_args = Vec::with_capacity(1 + explicit_values.len());
        method_args.push(receiver);
        method_args.extend_from_slice(&explicit_values);
        let result = if ctx.ir().get(func).is_external()
            && let Some((first, rest)) = method_args.split_first()
        {
            let return_type = ctx.ir().get_view(func).get_return_type();
            let func_name = ctx.ir().get_view(func).name();
            ctx.dyn_method_call(*first, func_name, rest, return_type)
        } else {
            ctx.call(func, &method_args, ret_ty)
        };

        for callback in callbacks
            .iter()
            .filter(|callback| callback.order == slynx_hir::CallbackOrder::After)
        {
            self.lower_callback_call(
                LowerCallbackCall {
                    callback,
                    component,
                    component_value,
                    explicit_values: &explicit_values,
                    result: Some(result),
                    span,
                },
                ctx,
            )?;
        }

        Ok(result)
    }

    fn lower_struct_literal(
        &mut self,
        name: TermId,
        fields: &[Spanned<PoolId<HirExpression>>],
        span: Span,
        ctx: &mut FunctionContext,
    ) -> Result<Value, CodegenError> {
        let ty = self.types.get_mapped_type(&name).ok_or(CodegenError::new(
            CodegenErrorKind::IRTypeNotRecognized(name),
            span,
            ctx.file(),
        ))?;
        let field_values: Vec<Value> = fields
            .iter()
            .map(|v| self.lower_expression(*v, ctx))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ctx.struct_literal(ty, &field_values))
    }

    fn lower_field_access(
        &mut self,
        expr: Spanned<PoolId<HirExpression>>,
        field_index: u16,
        field_name: Option<SymbolPointer>,
        ctx: &mut FunctionContext,
    ) -> Result<Value, CodegenError> {
        let ty = self.hir[expr.data].ty.term;

        let view_call = if let Some(component) = self.hir.view(ty).nominal().is_component() {
            if component
                .property_kind(field_index as usize)
                .is_some_and(|kind| matches!(kind, ComponentPropertyKind::View))
            {
                let view_funcs = self.view_functions.get(&ty).cloned().unwrap_or_default();
                let func = *view_funcs
                    .get(&(field_index as usize))
                    .ok_or(CodegenError::new(
                        CodegenErrorKind::IRTypeNotRecognized(ty),
                        expr.span,
                        ctx.file(),
                    ))?;
                let ret_ty = {
                    let ir = ctx.ir();
                    let func_ty = ir.get(func).ty();
                    let IRType::Function(fid) = ir.types.get_type(func_ty) else {
                        unreachable!()
                    };
                    ir.types.get_function_type(*fid).get_return_type()
                };
                Some((func, ret_ty))
            } else {
                None
            }
        } else {
            None
        };

        let value = self.lower_expression(expr, ctx)?;

        match () {
            _ if self.hir.is_external_type(ty) => {
                let name = self.intern_to_ir(
                    ctx.ir(),
                    field_name.expect("External field access must have a field name"),
                );
                Ok(ctx.dyn_get_field(value, name))
            }
            _ if let HirExpressionKind::Deref(inner) =
                self.hir.store.expressions[expr.data].kind =>
            {
                let file = ctx.file();
                let field_type =
                    self.types
                        .deref_field_type(inner, field_index as usize, ctx.ir(), file)?;
                let base = self.lower_expression(inner, ctx)?;

                let fp = ctx.field_ref(base, field_index);
                Ok(ctx.emit(Opcode::Deref, smallvec![fp], field_type))
            }
            _ if let Some((func, ret_ty)) = view_call => Ok(ctx.call(func, &[value], ret_ty)),
            _ => Ok(ctx.get_field(value, field_index)),
        }
    }

    fn generate_logic_and_instruction<'b>(
        &mut self,
        lhs_value: Value,
        rhs_value: Value,
        context: &mut FunctionContext<'b>,
    ) -> Result<Value, CodegenError> {
        let bool_type = context.ir().types.bool_type();
        let end_label = context.create_label("and_end");
        context
            .ir()
            .get_mut(end_label)
            .insert_arguments(&[bool_type]);

        let false_val = context.emit_const(false.into(), bool_type);
        context.branch_conditional(lhs_value, end_label, end_label, &[rhs_value], &[false_val]);
        context.block(end_label)?;
        Ok(context.block_param(end_label, 0))
    }

    fn generate_logic_or_instruction<'b>(
        &mut self,
        lhs_value: Value,
        rhs_value: Value,
        context: &mut FunctionContext<'b>,
    ) -> Result<Value, CodegenError> {
        let bool_type = context.ir().types.bool_type();
        let end_label = context.create_label("or_end");
        context
            .ir()
            .get_mut(end_label)
            .insert_arguments(&[bool_type]);

        let true_val = context.emit_const(true.into(), bool_type);
        context.branch_conditional(lhs_value, end_label, end_label, &[true_val], &[rhs_value]);
        context.block(end_label)?;
        Ok(context.block_param(end_label, 0))
    }
    pub(crate) fn handle_binary_expression<'b>(
        &mut self,
        lhs: Spanned<PoolId<HirExpression>>,
        rhs: Spanned<PoolId<HirExpression>>,
        op: &Operator,
        context: &mut FunctionContext<'b>,
    ) -> Result<Value, CodegenError> {
        let a = self.lower_expression(lhs, context)?;
        let b = self.lower_expression(rhs, context)?;

        let result = match op {
            Operator::LogicAnd => self.generate_logic_and_instruction(a, b, context)?,
            Operator::LogicOr => self.generate_logic_or_instruction(a, b, context)?,
            Operator::RightShift => context.shr(a, b),
            Operator::LeftShift => context.shl(a, b),
            Operator::Xor => context.xor(a, b),
            Operator::Add => context.add(a, b),
            Operator::Sub => context.sub(a, b),
            Operator::Star => context.mul(a, b),
            Operator::Remainder => context.rem(a, b),
            Operator::Slash => context.div(a, b),
            Operator::Equals => context.cmp(a, b),
            Operator::GreaterThan => context.gt(a, b),
            Operator::GreaterThanOrEqual => context.gte(a, b),
            Operator::LessThan => context.lt(a, b),
            Operator::LessThanOrEqual => context.lte(a, b),
            Operator::And => context.and(a, b),
            Operator::Or => context.or(a, b),
        };
        Ok(result)
    }

    pub(crate) fn lower_expression<'b>(
        &mut self,
        expr: Spanned<PoolId<HirExpression>>,
        context: &mut FunctionContext<'b>,
    ) -> Result<Value, CodegenError> {
        let file = context.file();
        // Pre-compute type IDs from the ir to avoid borrow conflicts
        let (bool_ty, float_ty, int_ty) = {
            let ir = context.ir();
            (
                ir.types.bool_type(),
                ir.types.f32_type(),
                ir.types.int_type(32),
            )
        };
        let expression = &self.hir[expr.data];
        let value = match &expression.kind {
            HirExpressionKind::Deref(inner) => {
                let inner = self.lower_expression(*inner, context)?;
                let ty = self.types.get_or_create_ir_type(
                    expression.ty.term,
                    expr.span,
                    context.ir(),
                    file,
                )?;
                context.emit(Opcode::Deref, smallvec![inner], ty)
            }

            HirExpressionKind::Reference(inner) => {
                let inner = self.lower_expression(*inner, context)?;
                let ty = self.types.get_or_create_ir_type(
                    expression.ty.term,
                    expr.span,
                    context.ir(),
                    file,
                )?;
                context.emit(Opcode::Ref, smallvec![inner], ty)
            }

            HirExpressionKind::ArrayIndex(arr, index) => {
                let index = self.lower_expression(*index, context)?;
                let arr = self.lower_expression(*arr, context)?;
                let ty = self.types.get_or_create_ir_type(
                    expression.ty.term,
                    expr.span,
                    context.ir(),
                    file,
                )?;
                context.emit(Opcode::ArrayGet, smallvec![arr, index], ty)
            }
            HirExpressionKind::Array(arr) => {
                let values = arr
                    .iter()
                    .map(|expr| self.lower_expression(*expr, context))
                    .collect::<Result<Vec<_>, _>>()?;
                let value_type = self.types.get_or_create_ir_type(
                    expression.ty.term,
                    expr.span,
                    context.ir(),
                    file,
                )?;
                context.emit(Opcode::Array, values, value_type)
            }
            HirExpressionKind::Vector(vec) => {
                let values = vec
                    .iter()
                    .map(|expr| self.lower_expression(*expr, context))
                    .collect::<Result<Vec<_>, _>>()?;
                let value_type = self.types.get_or_create_ir_type(
                    expression.ty.term,
                    expr.span,
                    context.ir(),
                    file,
                )?;
                context.emit(Opcode::Vector, values, value_type)
            }
            HirExpressionKind::Static { id } => {
                match self.ensure_static(*id, context.ir(), file)? {
                    StaticStorage::Extern(ty) => {
                        let name = self.hir.get_name(self.hir.get_file(id.owner)[id.term].name);
                        let name = context.ir().strings.intern(name);
                        context.emit(Opcode::GlobalExtern(name), SmallVec::new(), ty)
                    }
                    StaticStorage::Global(global) => {
                        let ty = context.ir().get_view(global).ty();
                        context.emit(Opcode::Global(global), SmallVec::new(), ty)
                    }
                }
            }
            HirExpressionKind::Tuple(vector) => self.lower_tuple_expression(vector, context)?,
            HirExpressionKind::StringLiteral(v) => {
                let string = self.intern_to_ir(context.ir(), *v);
                let str_ty = context.ir().types.str_type();
                context.emit_const(Operand::String(string), str_ty)
            }
            HirExpressionKind::True | HirExpressionKind::False => context.emit_const(
                Operand::Bool(matches!(expression.kind, HirExpressionKind::True)),
                bool_ty,
            ),
            HirExpressionKind::Float(f) => context.emit_const(Operand::Float(f.0 as f64), float_ty),
            HirExpressionKind::Int(i) => context.emit_const(Operand::Int(*i as i64), int_ty),
            HirExpressionKind::FunctionRef(name) => {
                let func = *self.functions.get(name).ok_or_else(|| {
                    CodegenError::new(
                        CodegenErrorKind::DeclarationNotRecognized((*name).into()),
                        expr.span,
                        file,
                    )
                })?;
                let ty = self.types.get_or_create_ir_type(
                    expression.ty.term,
                    expr.span,
                    context.ir(),
                    file,
                )?;
                context.emit(Opcode::FuncRef(func), SmallVec::new(), ty)
            }
            HirExpressionKind::FunctionCall { name, args, .. } => {
                self.lower_function_call(*name, args, context)?
            }
            HirExpressionKind::CallWithCallbacks {
                component,
                property_index,
                method,
                args,
                callbacks,
            } => self.lower_call_with_callbacks(
                LowerCallWithCallbackDescriptor {
                    component: *component,
                    property_index: *property_index,
                    method: *method,
                    args,
                    callbacks,
                    span: expr.span,
                },
                context,
            )?,
            HirExpressionKind::Binary { lhs, op, rhs } => {
                self.handle_binary_expression(*lhs, *rhs, op, context)?
            }
            HirExpressionKind::Identifier(id) => {
                if let Some(value) = context.get_variable(*id) {
                    match self.ownership.expression_use(expr.data) {
                        Some(ExpressionUse::Move) => context.mov(value),
                        Some(ExpressionUse::Borrow) | Some(ExpressionUse::BorrowMut) => {
                            // Reference-taking is handled by the Reference expression kind
                            value
                        }
                        _ => value,
                    }
                } else {
                    return Err(CodegenError::new(
                        CodegenErrorKind::UnrecognizedVariable(*id),
                        expr.span,
                        context.file(),
                    ));
                }
            }
            HirExpressionKind::Object { name, fields } => {
                let name = self.hir.view(*name).nominal().data();
                self.lower_struct_literal(name, fields, expr.span, context)?
            }
            HirExpressionKind::FieldAccess {
                expr,
                field_index,
                field_name,
            } => self.lower_field_access(*expr, *field_index as u16, *field_name, context)?,
            HirExpressionKind::Component(c) => self.get_component_expression(*c, context, None)?,
            HirExpressionKind::ChildAccess { expr, child_index } => {
                let parent = self.lower_expression(*expr, context)?;
                let ty = self.types.get_or_create_ir_type(
                    expression.ty.term,
                    expr.span,
                    context.ir(),
                    file,
                )?;
                context.emit(Opcode::GetChild(*child_index as u16), smallvec![parent], ty)
            }
            HirExpressionKind::If {
                condition,
                then_branch,
                else_branch,
            } => self.lower_if_expression(condition, then_branch, else_branch, context)?,
            HirExpressionKind::Enum { variant, args, .. } => {
                self.lower_enum(context, expression.ty.term, *variant, args, expr.span)?
            }
            HirExpressionKind::Matches {
                value,
                variant,
                args,
            } => self.lower_matches(value, *variant, args, context)?,
        };

        Ok(value)
    }

    fn lower_matches(
        &mut self,
        hir_value: &Spanned<PoolId<HirExpression>>,
        variant: usize,
        args: &[Spanned<PoolId<HirExpression>>],
        ctx: &mut FunctionContext,
    ) -> Result<Value, CodegenError> {
        let value = self.lower_expression(*hir_value, ctx)?;

        let then_label = ctx.create_label("matches_then");
        let end_label = ctx.create_label("matches_end");

        let int_type = ctx.ir().types.int_type(32);
        let bool_type = ctx.ir().types.bool_type();

        let false_value = ctx.emit_const(Operand::Bool(false), bool_type);

        let expr_view = self.hir.view(hir_value.data);
        let enum_type = expr_view.ty_viewer().nominal();
        let layout = self
            .types
            .enum_layout(&enum_type.data(), hir_value.span, ctx.file())?
            .clone();

        let discriminant = enum_type
            .is_enum()
            .ok_or(CodegenError::new(
                CodegenErrorKind::NotAnEnum(enum_type.data()),
                hir_value.span,
                ctx.file(),
            ))?
            .variants()
            .get(variant)
            .ok_or(CodegenError::new(
                CodegenErrorKind::InvalidVariantIndex(enum_type.data(), variant),
                hir_value.span,
                ctx.file(),
            ))?
            .discriminant;

        let cond = {
            let tag_value = ctx.get_field(value, 0);
            let variant_int = ctx.emit_const(Operand::Int(discriminant as i64), int_type);
            ctx.cmp(tag_value, variant_int)
        };

        if args.is_empty() {
            return Ok(cond);
        }
        // A non-empty pattern implies the matched variant carries a payload, so
        // the enum must have the payload union registered in its layout.
        let key = enum_type.data();
        layout.union_type.ok_or(CodegenError::new(
            CodegenErrorKind::MissingEnumPayload(key),
            hir_value.span,
            ctx.file(),
        ))?;
        ctx.branch_conditional(cond, then_label, end_label, &[], &[false_value]);
        let union_value = ctx.get_field(value, 1);

        {
            //then label
            //pretty simple idea. this is the same as tag && payload.field0 == arg0 && payload.field1 == arg1 && ...
            //this can be implemented as
            //main:
            // cmpbranch tag == payload.field0, then, end(false)
            // then:
            //  cmpbranch payload.field1 == arg1, then2, end(false)
            //then2:
            //  cmpbranch payload.field2 == arg2, then3, end(false)
            //then3: in case, the last one, whatever
            //  br else(payload.field3 == arg3)
            //
            //This might be able to optimize by
            //then2:
            // cmp branch payload.field2 == arg2, end(payload.field3 == arg3), end(false).
            //But this will not be a thing yet
            ctx.block(then_label)?;
            let mut args = args
                .iter()
                .map(|arg| self.lower_expression(*arg, ctx))
                .collect::<Result<Vec<_>, _>>()?;
            let (fields, last_field, last_arg): (Vec<_>, _, _) = {
                let payload = ctx.get_field(union_value, variant as u16);
                let mut fields: Vec<Value> = args
                    .iter()
                    .enumerate()
                    .map(|(i, _)| ctx.get_field(payload, i as u16))
                    .collect();
                let last_field = fields
                    .pop()
                    .expect("previous check found fields not empty but it is?");
                let last_arg = args
                    .pop()
                    .expect("previous check found args not empty but it is?");
                (fields, last_field, last_arg)
            };
            let mut current_label: IRPointer<Label, 1>;
            for (field, arg) in fields.into_iter().zip(args) {
                let field_check = ctx.cmp(arg, field);
                let then_next = ctx.create_label("then_next_field");
                ctx.branch_conditional(field_check, then_next, end_label, &[], &[false_value]);
                current_label = then_next;
                ctx.block(current_label)?;
            }
            let last_cmp = ctx.cmp(last_arg, last_field);
            ctx.branch(end_label, &[last_cmp]);
        };

        Ok(ctx.block_param(end_label, 0))
    }

    fn lower_if_expression(
        &mut self,
        condition: &Spanned<PoolId<HirExpression>>,
        then_branch: &[Spanned<PoolId<HirStatement>>],
        else_branch: &Option<Vec<Spanned<PoolId<HirStatement>>>>,
        ctx: &mut FunctionContext,
    ) -> Result<Value, CodegenError> {
        let cond = self.lower_expression(*condition, ctx)?;

        let then_label = ctx.create_label("then_label");
        let else_label = ctx.create_label("else_label");
        let end_label = ctx.create_label("end_label");

        ctx.branch_conditional(cond, then_label, else_label, &[], &[]);

        ctx.block(then_label)?;
        self.lower_if_branch(then_branch, end_label, ctx)?;

        ctx.block(else_label)?;
        self.lower_if_branch(else_branch.as_deref().unwrap_or(&[]), end_label, ctx)?;

        ctx.block(end_label)?;
        if ctx.ir().get(end_label).arguments().is_empty() {
            Ok(Value::VOID)
        } else {
            Ok(ctx.block_param(end_label, 0))
        }
    }
}

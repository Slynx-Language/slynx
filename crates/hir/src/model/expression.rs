//! Expression Nodes
//!
//! This module defines the [`HirExpression`] structure and its variants,
//! representing all possible expressions in the HIR.
//!
//! # Overview
//!
//! Expressions are the fundamental building blocks of computation in Slynx.
//! They produce values and can be composed to form more complex computations.
//! In the HIR, every expression has:
//!
//! - A unique [`ExpressionId`] for identification
//! - A [`TermId`] representing its type
//! - A [`HirExpressionKind`] describing what kind of expression it is
//! - A source [`Span`] for error reporting
//!
//! # Categories
//!
//! ## Literals
//! - [`Int`](HirExpressionKind::Int) — Integer literals
//! - [`Float`](HirExpressionKind::Float) — Floating-point literals
//! - [`StringLiteral`](HirExpressionKind::StringLiteral) — String literals
//! - [`Bool`](HirExpressionKind::Bool) — Boolean literals
//!
//! ## Composite
//! - [`Tuple`](HirExpressionKind::Tuple) — Tuple expressions
//! - [`Object`](HirExpressionKind::Object) — Object construction
//! - [`Component`](HirExpressionKind::Component) — Component construction
//!
//! ## Operations
//! - [`Binary`](HirExpressionKind::Binary) — Binary operations
//! - [`FieldAccess`](HirExpressionKind::FieldAccess) — Field access
//! - [`FunctionCall`](HirExpressionKind::FunctionCall) — Function calls
//!
//! ## Control Flow
//! - [`If`](HirExpressionKind::If) — Conditional expressions
//!
//! ## References
//! - [`Identifier`](HirExpressionKind::Identifier) — Variable references
//!
//! # Examples
//!
//! ```text
//! // Integer literal
//! let expr = HirExpression {
//!     ty: int_type_id, // int type
//!     kind: HirExpressionKind::Int(42),
//! };
//!
//! // Binary operation: a + b
//! let add_expr = HirExpression {
//!     ty: int_type_id,
//!     kind: HirExpressionKind::Binary {
//!         lhs: a_expr,
//!         op: Operator::Add,
//!         rhs: b_expr,
//!     },
//! };
//! ```
//!
//! # See Also
//!
//! - [`HirExpressionKind`] — Enum of all expression kinds
//! - [`crate::hir::model::HirStatement`] — Statement nodes
//! - [`crate::hir::implementation::expression::resolve_expr`] — Expression resolution

use crate::{
    DeclarationId, HirCallbackInvocation, HirFunctionDeclaration, HirStaticDeclaration, Owned,
    SymbolPointer, VariableId, model::HirStatement, term::TermId,
};

use common::{Operator, Spanned, pool::PoolId};
use ordered_float::OrderedFloat;

/// A property assignment within a component construction expression.
///
/// Links a property index (position within the component's property list) to
/// the [`HirExpression`] that computes its value at runtime.
#[derive(Debug, PartialEq, Eq, Hash, Clone)]
pub struct PropertyExpression {
    /// The property index this expression will be applied to
    index: usize,
    /// The expression of the property
    expr: Spanned<PoolId<HirExpression>>,
}

impl PropertyExpression {
    /// Creates a new [`PropertyExpression`] with the given property `index` and its value `expr`.
    pub fn new(index: usize, expr: Spanned<PoolId<HirExpression>>) -> Self {
        Self { index, expr }
    }

    /// Returns the property index this expression is assigned to.
    pub fn index(&self) -> usize {
        self.index
    }

    /// Returns a shared reference to the property value expression.
    pub fn expr(&self) -> &Spanned<PoolId<HirExpression>> {
        &self.expr
    }
}

/// A child assignment within a component construction expression.
///
/// Links a child slot index to the component expression that initializes it.
#[derive(Debug, PartialEq, Eq, Hash, Clone)]
pub struct ComponentChildExpression {
    index: usize,
    expr: Spanned<PoolId<HirComponentExpression>>,
}

impl ComponentChildExpression {
    pub fn new(index: usize, expr: Spanned<PoolId<HirComponentExpression>>) -> Self {
        Self { index, expr }
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn expr(&self) -> &Spanned<PoolId<HirComponentExpression>> {
        &self.expr
    }
}

#[derive(Debug, Clone)]
pub struct HirComponentExpression {
    /// The type of the component.
    pub name: TermId,
    /// The properties of this component
    pub properties: Vec<PropertyExpression>,
    /// The children of this component
    pub children: Vec<ComponentChildExpression>,
}

/// A place represents a memory location that can be read from, written to,
/// moved from, or borrowed. Places are the foundation for ownership and
/// borrow checking.
///
/// # Examples
///
/// ```text
/// a          → Variable(a)
/// a.x        → Field { place: Variable(a), index: 0, name: "x" }
/// a.x.y      → Field { place: Field { place: Variable(a), ... }, ... }
/// a[i]       → Index { place: Variable(a), index: i }
/// *a         → Deref { place: Variable(a) }
/// f()        → Temporary(call_expr)
/// f().x      → Field { place: Temporary(call_expr), ... }
/// ```
#[derive(Debug)]
pub enum HirPlace {
    /// A named local variable.
    Variable(VariableId),
    /// A temporary value produced by an expression (e.g., function call result).
    Temporary(PoolId<HirExpression>),
    /// A field projection from a parent place.
    Field {
        /// The parent place being projected from.
        place: PoolId<HirPlace>,
        /// The index of the field within the containing type.
        index: usize,
        /// The field name (for diagnostics and externals).
        name: Option<SymbolPointer>,
    },
    /// An index projection from a parent place (arrays, vectors).
    Index {
        /// The parent place being indexed.
        place: PoolId<HirPlace>,
        /// The index expression.
        index: PoolId<HirExpression>,
    },
    /// A dereference projection from a parent place.
    Deref {
        /// The parent place being dereferenced.
        place: PoolId<HirPlace>,
    },
}

/// An expression node in the HIR.
///
/// Every expression in the HIR is represented by this structure, which
/// contains the expression's kind, type, unique identifier, and source location.
///
/// # Fields
///
/// - `id` — A unique identifier for this expression
/// - `ty` — The expression's type, as a [`TermId`]
/// - `kind` — What kind of expression this is (literal, binary, call, etc.)
/// - `span` — The source location of this expression
///
/// # Immutability
///
/// Expressions are typically immutable once created. The HIR generation phase
/// constructs expressions and stores them in the declaration tree.
///
/// # Type Information
///
/// Every expression has a type, even if it's the special `Infer` type that
/// will be filled in during type checking. This allows for early detection
/// of type errors and better code completion.
///
/// # Examples
///
/// ```text
/// // Create a binary addition expression
/// let add_expr = HirExpression {
///     ty: int_type,
///     kind: HirExpressionKind::Binary {
///         lhs: lhs_expr,
///         op: Operator::Add,
///         rhs: rhs_expr,
///     },
/// };
/// ```
///
/// # Implementation Notes
///
/// - The `#[repr(C)]` attribute ensures a predictable memory layout, which is
///   important for FFI and stable ABI
/// - Expressions form a tree structure through the use of `Box` for sub-expressions
/// - The `ExpressionId` is used for tracking and debugging, but doesn't affect
///   the semantics of the program
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HirExpression {
    /// The type of this expression.
    ///
    /// Every expression has a type, which may be:
    /// - A concrete type (int, bool, etc.)
    /// - A reference to a user-defined type
    /// - The special `Infer` type, indicating the type should be inferred
    ///
    /// This field is used during type checking to ensure type correctness.
    pub ty: Owned<TermId>,

    /// The kind of expression this is.
    ///
    /// This enum determines what the expression represents and what sub-expressions
    /// or values it contains. See [`HirExpressionKind`] for all possible variants.
    pub kind: HirExpressionKind,
}

/// The kind of an expression.
///
/// This enum describes all possible expression forms in the Slynx language.
/// Each variant represents a different way to produce a value, from simple
/// literals to complex function calls and object constructions.
///
/// # Categories
///
/// ## Literals
/// Simple values written directly in source code.
///
/// - [`Int`](HirExpressionKind::Int) — Integer literals like `42` or `-10`
/// - [`Float`](HirExpressionKind::Float) — Floating-point literals like `3.14` or `2.0`
/// - [`StringLiteral`](HirExpressionKind::StringLiteral) — String literals like `"hello"`
/// - [`Bool`](HirExpressionKind::Bool) — Boolean literals `true` and `false`
///
/// ## Composite
/// Expressions that combine multiple values into a single value.
///
/// - [`Tuple`](HirExpressionKind::Tuple) — Tuple expressions like `(1, "hello", true)`
/// - [`Object`](HirExpressionKind::Object) — Object construction like `Person(name: "Alice", age: 30)`
/// - [`Component`](HirExpressionKind::Component) — Component construction like `Button(label: "Click me")`
///
/// ## Operations
/// Expressions that perform computations.
///
/// - [`Binary`](HirExpressionKind::Binary) — Binary operations like `a + b` or `x && y`
/// - [`FieldAccess`](HirExpressionKind::FieldAccess) — Field access like `person.name`
/// - [`FunctionCall`](HirExpressionKind::FunctionCall) — Function calls like `print("hello")`
///
/// ## Control Flow
/// Expressions that control program execution.
///
/// - [`If`](HirExpressionKind::If) — Conditional expressions like `if condition { true } else { false }`
///
/// ## References
/// Expressions that refer to other values.
///
/// - [`Identifier`](HirExpressionKind::Identifier) — Variable references like `x`
///
/// # Examples
///
/// ```text
/// // Integer literal expression
/// let int_expr = HirExpressionKind::Int(42);
///
/// // String literal expression
/// let str_expr = HirExpressionKind::StringLiteral(name);
///
/// // Boolean literal expression
/// let bool_expr = HirExpressionKind::Bool(true);
///
/// // Tuple expression
/// let tuple_expr = HirExpressionKind::Tuple(vec![int_expr, bool_expr]);
///
/// // Binary operation expression
/// let binary_expr = HirExpressionKind::Binary {
///     lhs: lhs_expr,
///     op: Operator::Add,
///     rhs: rhs_expr,
/// };
/// ```
///
/// # Pattern Matching
///
/// You can use pattern matching to handle different expression kinds:
///
/// ```rust
/// # use slynx_hir::model::HirExpressionKind;
/// # let expr_kind = HirExpressionKind::Int(42);
/// match expr_kind {
///     HirExpressionKind::Int(value) => {
///         println!("Integer: {}", value);
///     }
///     HirExpressionKind::StringLiteral(s) => {
///         println!("String: {:?}", s);
///     }
///     HirExpressionKind::Binary { lhs, op, rhs } => {
///         println!("Binary operation: {:?}", op);
///     }
///     _ => {
///         println!("Other expression kind");
///     }
/// }
/// ```
#[derive(Debug, PartialEq, Eq, Hash, Clone)]
pub enum HirExpressionKind {
    /// An integer literal expression.
    ///
    /// # Example
    ///
    /// ```slynx
    /// let x = 42;
    /// let y = -10;
    /// ```
    ///
    /// The value is stored as a 64-bit signed integer. Its type is inferred from the surrounding context and defaults to `sint32`
    Int(i64),

    /// A string literal expression.
    ///
    /// # Example
    ///
    /// ```slynx
    /// let message = "Hello, world!";
    /// ```
    StringLiteral(SymbolPointer),

    /// A floating-point literal expression.
    ///
    /// # Example
    ///
    /// ```slynx
    /// let pi = 3.14159;
    /// let gravity = 9.8;
    /// ```
    ///
    /// The float type is 32-bit (`float`).
    Float(OrderedFloat<f32>),

    True,
    False,

    /// A tuple expression.
    ///
    /// Tuples group multiple values of potentially different types into a
    /// single compound value. Elements are accessed by numeric index.
    ///
    /// # Example
    ///
    /// ```slynx
    /// let point = (10, 20);
    /// let x = point.0;  // 10
    /// let y = point.1;  // 20
    /// ```
    ///
    /// # Fields
    ///
    /// - A vector of sub-expressions that make up the tuple elements
    Tuple(Vec<Spanned<PoolId<HirExpression>>>),

    /// A binary operation expression.
    ///
    /// Binary operations combine two expressions using an operator.
    ///
    /// # Example
    ///
    /// ```slynx
    /// let sum = a + b;
    /// let is_equal = x == y;
    /// let condition = p && q;
    /// ```
    ///
    /// # Fields
    ///
    /// - `lhs` — The left-hand side expression
    /// - `op` — The binary operator
    /// - `rhs` — The right-hand side expression
    Binary {
        /// Left-hand side operand.
        lhs: Spanned<PoolId<HirExpression>>,

        /// The binary operator.
        op: Operator,

        /// Right-hand side operand.
        rhs: Spanned<PoolId<HirExpression>>,
    },

    /// An identifier expression (variable reference).
    ///
    /// References a variable by its unique ID.
    ///
    /// # Example
    ///
    /// ```slynx
    /// let x = 42;
    /// let y = x;  // References variable x
    /// ```
    ///
    /// # Fields
    ///
    /// - The variable ID being referenced
    Identifier(VariableId),

    /// A component construction expression.
    ///
    /// Creates an instance of a user-defined component with specified
    /// property values and child members.
    ///
    /// # Example
    ///
    /// ```slynx
    /// component Button{
    ///     prop label: str = "Click me";
    /// }
    ///
    /// let button = Button {label: "Submit"};
    /// ```
    ///
    /// # Fields
    ///
    /// - `name` — The component's type ID
    /// - `values` — Property values and child members
    Component(Spanned<PoolId<HirComponentExpression>>),

    /// An object construction expression.
    ///
    /// Creates an instance of a user-defined object (struct) with specified
    /// field values.
    ///
    /// # Example
    ///
    /// ```slynx
    /// object Point { x: int, y: int }
    /// let p = Point(x: 10, y: 20);
    /// ```
    ///
    /// # Fields
    ///
    /// - `name` — The object's type ID
    /// - `fields` — Field value expressions in declaration order
    Object {
        /// The object's type ID.
        name: TermId,

        /// Field value expressions, in declaration order.
        fields: Vec<Spanned<PoolId<HirExpression>>>,
    },

    /// A field access expression.
    ///
    /// Accesses a field of a struct, object, or variable.
    ///
    /// # Example
    ///
    /// ```slynx
    /// object Person { name: str, age: int }
    /// let p = Person(name: "Alice", age: 30);
    /// let name = p.name;   // Accesses field 0
    /// let age = p.age;     // Accesses field 1
    /// ```
    ///
    /// # Fields
    ///
    /// - `expr` — The expression whose field is being accessed
    /// - `field_index` — The index of the field within the containing type
    /// - `field_name` — The field's name (always set; used by codegen for externals)
    FieldAccess {
        /// The expression being accessed (e.g., `p` in `p.name`).
        expr: Spanned<PoolId<HirExpression>>,

        /// The index of the field within the struct or object type.
        field_index: usize,

        /// The field's name symbol. Always present for named fields; used by
        /// codegen to emit `dyn_prop_get`/`dyn_prop_set` for external types.
        field_name: Option<SymbolPointer>,
    },

    ///An expression that represents the access on a child on some component.
    ChildAccess {
        expr: Spanned<PoolId<HirExpression>>,
        child_index: usize,
    },

    /// A function call expression.
    ///
    /// Invokes a function with the provided arguments.
    ///
    /// # Example
    ///
    /// ```slynx
    /// func add(a: int, b: int): int {
    ///     a + b
    /// }
    ///
    /// let result = add(3, 5);  // Calls function add
    /// ```
    ///
    /// # Fields
    ///
    /// - `name` — The function's declaration ID
    /// - `args` — Argument expressions
    FunctionCall {
        /// The declaration ID of the function being called.
        name: DeclarationId<HirFunctionDeclaration>,

        /// The argument expressions passed to the function.
        args: Vec<Spanned<PoolId<HirExpression>>>,

        /// The explicit generic type arguments supplied at the call site, if any.
        ///
        /// For a call like `compare<int>(a, b)` this holds the resolved `int`
        /// type id. Inside a generic function body, an argument may still be a
        /// [`HirType::GenericParam`] id (e.g. `identity<T>(x)`); it is resolved
        /// to a concrete type during monomorphization.
        generics: Vec<TermId>,
    },
    FunctionRef(DeclarationId<HirFunctionDeclaration>),

    /// An enum variant construction expression.
    ///
    /// Creates a value of the given enum variant. Raw and raw-valued variants
    /// carry no payload; associated and struct variants carry one value per
    /// payload field, in declaration order.
    ///
    /// # Example
    ///
    /// ```slynx
    /// enum Option {
    ///     None,
    ///     Some(int),
    /// }
    ///
    /// let some_value = Some(4);  // Enum construction
    /// let none_value = None;     // Raw variant construction
    /// ```
    ///
    /// # Fields
    ///
    /// - `ty` — The enum's type id (`HirType::Enum`)
    /// - `variant` — The index of the variant being constructed
    /// - `args` — Payload value expressions, in payload order
    Enum {
        /// The enum's type id.
        ty: TermId,
        /// The index of the variant being constructed.
        variant: usize,
        /// Payload value expressions, in payload order.
        args: Vec<Spanned<PoolId<HirExpression>>>,
    },

    /// A pattern-matching expression (`lhs matches Pattern`).
    ///
    /// Evaluates to `true` when the left-hand side value belongs to the given
    /// enum variant and (for payload variants) its payload equals the pattern's
    /// payload values.
    ///
    /// # Example
    ///
    /// ```slynx
    /// enum Option {
    ///     None,
    ///     Some(int),
    /// }
    ///
    /// let a = Some(4);
    /// let b = a matches Some(4);   // true
    /// let c = a matches None;      // false
    /// ```
    ///
    /// # Fields
    ///
    /// - `value` — The left-hand side expression
    /// - `variant` — The index of the variant being matched
    /// - `args` — Pattern payload value expressions, in payload order
    Matches {
        /// The left-hand side expression being matched.
        value: Spanned<PoolId<HirExpression>>,
        /// The index of the variant being matched.
        variant: usize,
        /// Pattern payload value expressions, in payload order.
        args: Vec<Spanned<PoolId<HirExpression>>>,
    },

    /// A conditional (if) expression.
    ///
    /// Evaluates a condition and executes one of two branches.
    /// Both branches must evaluate to the same type, or one must be void.
    ///
    /// # Example
    ///
    /// ```slynx
    /// let max = if a > b {
    ///     a
    /// } else {
    ///     b
    /// };
    /// ```
    ///
    /// # Fields
    ///
    /// - `condition` — The boolean condition expression
    /// - `then_branch` — Statements in the true branch
    /// - `else_branch` — Optional statements in the false branch
    If {
        /// The condition expression that determines which branch to execute.
        condition: Spanned<PoolId<HirExpression>>,

        /// The statements in the "then" branch (when condition is true).
        then_branch: Vec<Spanned<PoolId<HirStatement>>>,

        /// The optional statements in the "else" branch (when condition is false).
        ///
        /// If `None`, the else branch is empty (equivalent to `{}`).
        else_branch: Option<Vec<Spanned<PoolId<HirStatement>>>>,
    },
    Static {
        id: DeclarationId<HirStaticDeclaration>,
    },
    Array(Vec<Spanned<PoolId<HirExpression>>>),
    /// A vector literal, delimited by `{` and `}` in source. Unlike [`Array`](HirExpressionKind::Array),
    /// the size of a vector is dynamic.
    Vector(Vec<Spanned<PoolId<HirExpression>>>),
    ArrayIndex(
        Spanned<PoolId<HirExpression>>,
        Spanned<PoolId<HirExpression>>,
    ),
    Deref(Spanned<PoolId<HirExpression>>),
    Reference(Spanned<PoolId<HirExpression>>),
    /// A method call whose receiver is a direct component property field access,
    /// instrumented with zero or more property callbacks.
    CallWithCallbacks {
        /// The enclosing component expression (for example `self` or `self.child`).
        component: Spanned<PoolId<HirExpression>>,
        /// The property index inside the enclosing component.
        property_index: usize,
        /// The resolved method being called.
        method: DeclarationId<HirFunctionDeclaration>,
        /// The explicit method arguments, without the property receiver.
        args: Vec<Spanned<PoolId<HirExpression>>>,
        /// Before/after callbacks in declaration order.
        callbacks: Vec<HirCallbackInvocation>,
    },
}

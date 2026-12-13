# Number Systems

## Overview

Integer literals in Slynx can be written in four number bases: decimal, hexadecimal (`0x`), binary (`0b`), and octal (`0o`). Underscore separators (`_`) are accepted to improve the readability of large literals.

## Main Idea

The lexer recognizes the base prefix and converts the literal directly to the integer value. Underscores are ignored during parsing.

## Syntax

| Base | Prefix | Examples |
|------|---------|----------|
| Decimal | none | `42`, `0`, `1_000_000` |
| Hexadecimal | `0x` | `0xFF`, `0x2A`, `0x00ff00` |
| Binary | `0b` | `0b1010`, `0b0110`, `0b1111_0000` |
| Octal | `0o` | `0o77`, `0o071`, `0o172` |

## Rules

- Literal values are stored as 64-bit signed integers (`i64`), so a literal such as `0xFFFFFFFF` can be represented.
- The type of an integer literal comes from its context and defaults to `sint32`. A literal that does not fit the target integer type is rejected by the type checker.
- Literals larger than the 64-bit signed storage are rejected as malformed numbers by the lexer.
- Underscores may appear between digits, but not in positions that cause ambiguity:
  - they cannot be immediately before or after the decimal point of a float (`1._0` and `1_.0` are invalid);
  - a literal cannot end with an underscore (`1_` is invalid).
- Sequences like `4..0` are rejected as malformed numbers by the lexer.

## Examples

```slynx
func main(): int {
    let hex = 0x2A;       // 42
    let bin = 0b1010;     // 10
    let oct = 0o77;       // 63
    let dec = 1_000_000;  // 1.000.000
    let sep = 2_000_0_0_0; // 2.000.000
    dec
}
```

Number in expressions:

```slynx
func color(): int -> 0x00ff00;
```

## Interaction

- The lexer uses separate regexes for each base (`crates/lexer/src/tokens.rs`).
- Values are stored as `i64` and checked against the target integer type in the HIR.
- Numbers can appear in arithmetic expressions, style arguments (`Fg(0xff0000)`), bitwise operations, etc.

## Summary

- 4 bases supported: decimal, hex, binary, octal.
- Underscores allowed for readability.
- Literal values are `i64` (64-bit signed); their inferred type defaults to `sint32`.
- Values outside the target integer type are rejected by the type checker; values too large for `i64` or with misplaced underscores are rejected as `MalformedNumber`.

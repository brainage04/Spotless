#!/usr/bin/env python3
"""Fail when a text field would lose what was typed on a rotation, or after Android closed the app in the background."""

import argparse
import re
import sys
from pathlib import Path

FIELD = re.compile(r"\b((?:Outlined|Basic)?(?:Secure)?TextField|InputField)\s*(?=\()")
STATE_ARGUMENT = re.compile(r"\b(?:state|textFieldState)\s*=(?!=)")
OWN_STATE = re.compile(r"\bTextFieldState\s*(?=\()")
REASON = re.compile(r"//\s*typed text:\s*\S")
FUNCTION = re.compile(r"\bfun\s+(?:<[^>]*>\s*)?(?:[\w.<>?*, ]+\.)?(\w+)\s*(?=\()")
CALL = re.compile(r"\b([A-Z]\w*)\s*[({]")
SAVED_STATE = re.compile(r"\brememberSaveable\s*\((?:[^()]|\([^()]*\))*\bTextFieldState\.Saver\b(?:[^()]|\([^()]*\))*\)\s*\{\s*$")
UNSAVED = re.compile(r"\bva[lr]\s+(\w+)\b[^=\n{}]*?(?:\bby|=)\s*remember\s*(?:\([^(){}]*(?:\([^()]*\)[^(){}]*)*\)\s*)?\{\s*mutable\w*StateOf\b")
GUARD = re.compile(r"\b(if|when)\s*(?=[({])|\b(\w+)(?:\.value)?\?\.(?:let|run|also)\s*(?=\{)")
IF = re.compile(r"(if|when)\s*(?=\()")
SPACE = re.compile(r"\s*")
ELSE = re.compile(r"\s*\belse\b\s*")
LITERAL = re.compile(r'"""[\s\S]*?"""|"(?:\\.|[^"\\\n])*"|\'(?:\\.|[^\'\\\n])+\'|//[^\n]*|/\*[\s\S]*?\*/')
BRANCH = re.compile(r"([^\n;{}]*)->")
PAIRS = {"(": ")", "{": "}", "[": "]"}
SAVED_STATE_LENGTH = 400
SKIPPED = re.compile(r"(?:^|/)(?:build|\.[^/]+|src/(?:test|\w+Test))/")


def without_literals(text: str) -> str:
    """The code alone. Every character keeps its place, so positions and line numbers stay true."""
    return LITERAL.sub(lambda match: re.sub(r"[^\n]", " ", match[0]), text)


def closing(code: str, start: int) -> int:
    """The position after the bracket that closes the one at `start`."""
    depth, opening, end = 0, code[start], PAIRS[code[start]]
    for at in range(start, len(code)):
        if code[at] == opening:
            depth += 1
        elif code[at] == end:
            depth -= 1
            if depth == 0:
                return at + 1
    return len(code)


def top_level(arguments: str) -> str:
    """The arguments of a call without what is nested in them."""
    kept, at = [], 1
    while at < len(arguments) - 1:
        if arguments[at] in PAIRS:
            at = closing(arguments, at)
        else:
            kept.append(arguments[at])
            at += 1
    return "".join(kept)


def body_after(code: str, at: int) -> str:
    """The function body, block or call that starts at or after `at`."""
    while at < len(code) and code[at] not in "{=(\n":
        at += 1
    if at < len(code) and code[at] == "{":
        return code[at:closing(code, at)]
    end = re.compile(r"\n\s*\n|\n\s*(?:@\w+\s+)?(?:\w+ )*fun ").search(code, at)
    return code[at:end.start() if end else len(code)]


def block_at(code: str, at: int) -> int:
    """The position after the block, the call or the whole chain of `if` and `else` that starts at `at`."""
    if code[at:at + 1] == "{":
        return closing(code, at)
    if condition := IF.match(code, at):
        end = block_at(code, SPACE.match(code, closing(code, condition.end())).end())
        other = ELSE.match(code, end) if condition[1] == "if" else None
        return block_at(code, other.end()) if other else end
    line = code.find("\n", at)
    line = line if line >= 0 else len(code)
    bracket = re.compile(r"[({]").search(code, at, line)
    if not bracket:
        return line
    end = closing(code, bracket.start())
    return closing(code, trailing.end()) if (trailing := re.compile(r"[ \t]*(?=\{)").match(code, end)) else end


def guarded(code: str, match: re.Match) -> tuple[str, str]:
    """What a condition asks, and all the code that it decides about."""
    start = match.end()
    if match[2]:
        return match[2], code[start:closing(code, start)]
    if code[start] == "{":  # `when` without a subject: every branch has a condition of its own
        inside = code[start:closing(code, start)]
        return " ".join(BRANCH.findall(inside)), inside
    end = closing(code, start)
    return code[start:end], code[end:block_at(code, match.start())]


def problems(sources: dict[str, str]) -> list[str]:
    found = []
    codes = {name: without_literals(text) for name, text in sources.items()}
    functions = []
    for name, code in codes.items():
        for match in FUNCTION.finditer(code):
            body = body_after(code, closing(code, match.end()))
            is_private = bool(re.search(r"\bprivate\b[^\n]*$", code[:match.start()]))
            functions.append((name, match[1], body, code.index(body, match.end()), is_private))
    own = {(name, function) for name, function, *_ in functions}
    shared = {}
    for name, function, _, _, is_private in functions:
        if not is_private:
            shared.setdefault(function, set()).add((name, function))

    def called(name: str, code: str) -> set[tuple[str, str]]:
        """A file's own function hides one of the same name elsewhere."""
        return {target for function in CALL.findall(code)
                for target in ([(name, function)] if (name, function) in own else shared.get(function, ()))}

    calls = {}
    for name, function, body, *_ in functions:
        calls.setdefault((name, function), set()).update(called(name, body))
    asks = {(name, function) for name, function, body, *_ in functions if FIELD.search(body)}
    while more := {function for function, targets in calls.items() if targets & asks} - asks:
        asks |= more

    def report(name: str, at: int, text: str) -> None:
        found.append(f"{name}:{codes[name].count(chr(10), 0, at) + 1}: {text}")

    def has_reason(name: str, at: int) -> bool:
        """A reason stands on the line itself or alone on the line before."""
        lines, line = sources[name].splitlines(), codes[name].count("\n", 0, at)
        return bool(REASON.search(lines[line]) or line and REASON.match(lines[line - 1].strip()))

    for name, code in codes.items():
        for match in FIELD.finditer(code):
            if re.search(r"\bfun\s+$", code[:match.start()]):
                continue
            if not STATE_ARGUMENT.search(top_level(code[match.end():closing(code, match.end())])):
                report(name, match.start(), f"{match[1]} has no `state =`. Pass a rememberTextFieldState(), which saves itself.")
        for match in OWN_STATE.finditer(code):
            if SAVED_STATE.search(code[max(0, match.start() - SAVED_STATE_LENGTH):match.start()]):
                continue
            if not has_reason(name, match.start()):
                report(name, match.start(), "TextFieldState() is not saved. Use rememberTextFieldState(), "
                                            "or say why not on this line: `// typed text: <reason>`.")
    for name, _, body, start, _ in functions:
        unsaved = {match[1]: start + match.start() for match in UNSAVED.finditer(body) if not has_reason(name, start + match.start())}
        for match in GUARD.finditer(body) if unsaved else ():
            condition, code = guarded(body, match)
            if FIELD.search(code) or not asks.isdisjoint(called(name, code)):
                for state in unsaved.keys() & set(re.findall(r"\w+", condition)):
                    report(name, unsaved[state], f"`{state}` decides whether a text field shows, and is not saved. Use rememberSaveable, "
                                                 "or say why not on this line: `// typed text: <reason>`.")
    return sorted(set(found))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("project", nargs="?", type=Path, default=Path(__file__).resolve().parent)
    project = parser.parse_args().project
    files = {path.relative_to(project).as_posix(): path for path in sorted(project.rglob("*.kt"))}
    sources = {name: path.read_text(encoding="utf-8") for name, path in files.items() if not SKIPPED.search(name)}
    if not sources:
        parser.error(f"no Kotlin sources in {project}")
    found = problems(sources)
    print("\n".join(found), file=sys.stderr, end="\n" if found else "")
    return 1 if found else 0


if __name__ == "__main__":
    sys.exit(main())

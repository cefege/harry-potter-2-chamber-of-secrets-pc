"""Lexical replacement of recovered class defaultproperties blocks."""


def replace_defaultproperties(source: str, replacement: str) -> str:
    """Replace the sole top-level defaultproperties block, or append one.

    Comments and quoted UnrealScript literals are opaque. Malformed source is
    rejected rather than risking a replacement across an unrelated region.
    The replacement itself is assumed to have already been validated.
    """
    length = len(source)
    position = 0
    depth = 0
    block_start = None
    block_end = None
    awaiting_block = False
    in_default_block = False

    def identifier_character(char: str) -> bool:
        return char == "_" or "a" <= char <= "z" or "A" <= char <= "Z" or "0" <= char <= "9"

    while position < length:
        char = source[position]
        if char.isspace():
            position += 1
            continue
        if source.startswith("//", position):
            end = source.find("\n", position + 2)
            position = length if end == -1 else end + 1
            continue
        if source.startswith("/*", position):
            end = source.find("*/", position + 2)
            if end == -1:
                raise ValueError("unterminated block comment")
            position = end + 2
            continue
        if awaiting_block:
            if char != "{":
                raise ValueError("defaultproperties must be followed by a brace block")
            awaiting_block = False
            in_default_block = True
            depth += 1
            position += 1
            continue
        if char in ('"', "'"):
            quote = char
            position += 1
            while position < length:
                if source[position] == "\\":
                    position += 2
                elif source[position] == quote:
                    position += 1
                    break
                else:
                    position += 1
            else:
                raise ValueError("unterminated quoted literal")
            continue
        if char == "{":
            depth += 1
            position += 1
            continue
        if char == "}":
            if depth == 0:
                raise ValueError("unmatched closing brace")
            depth -= 1
            position += 1
            if in_default_block and depth == 0:
                block_end = position
                in_default_block = False
            continue
        if identifier_character(char):
            start = position
            position += 1
            while position < length and identifier_character(source[position]):
                position += 1
            if depth == 0 and source[start:position].lower() == "defaultproperties":
                if block_start is not None:
                    raise ValueError("duplicate top-level defaultproperties blocks")
                block_start = start
                awaiting_block = True
            continue
        position += 1

    if awaiting_block:
        raise ValueError("defaultproperties must be followed by a brace block")
    if depth:
        raise ValueError("unterminated brace block")
    if block_start is not None:
        return source[:block_start] + replacement + source[block_end:]
    separator = "" if not source or source.endswith(("\n", "\r")) else "\n"
    return source + separator + replacement

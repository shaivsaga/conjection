"""Parse external JSON once, at the boundary. Code past these types can rely on them.

Every parser rejects missing, unknown, duplicate and mistyped fields, so a
misspelled key is an error instead of a silent default.
"""
from __future__ import annotations
import json
import re
from dataclasses import dataclass
from datetime import datetime
from typing import Any, Callable, Mapping

SCOPES = ('record-improvement', 'exact-minimum', 'new-bound',
          'conditional-reduction', 'known-formalization')
LEDGER_FIELDS = ('formal_conjectures_main', 'open_prs', 'palomar', 'oma_left_to_solve',
                 'literature_uhd', 'limitations')
DECISIONS = ('GO', 'HOLD', 'KILL')
MODES = ('bounded', 'live')
ARMS = ('raw', 'v1b')
ALLOWED_AXIOMS = frozenset({'propext', 'Classical.choice', 'Quot.sound'})
HEX64 = re.compile(r'[0-9a-f]{64}')
HEX40 = re.compile(r'[0-9a-f]{40}')


class ContractError(ValueError):
    """External data does not have the documented shape."""


def need(ok: Any, reason: str) -> None:
    if not ok:
        raise ContractError(reason)


def load_json(raw: bytes | str) -> Any:
    def pairs(items):
        result = dict(items)
        need(len(result) == len(items), 'duplicate JSON key')
        return result

    def constant(name):
        raise ContractError('non-finite number ' + name)
    try:
        return json.loads(raw, object_pairs_hook=pairs, parse_constant=constant)
    except (UnicodeDecodeError, json.JSONDecodeError) as err:
        raise ContractError('invalid JSON: ' + str(err)) from None


Check = Callable[[Any], bool]


def text(value: Any) -> bool:
    return isinstance(value, str) and bool(value.strip())


def string(value: Any) -> bool:
    return isinstance(value, str)


def count(value: Any) -> bool:
    return type(value) is int and value >= 0


def flag(value: Any) -> bool:
    return type(value) is bool


def seconds(value: Any) -> bool:
    return type(value) in (int, float) and value >= 0


def sha256(value: Any) -> bool:
    return isinstance(value, str) and HEX64.fullmatch(value) is not None


def revision(value: Any) -> bool:
    return isinstance(value, str) and HEX40.fullmatch(value) is not None


def one_of(*allowed: str) -> Check:
    return lambda value: isinstance(value, str) and value in allowed


def list_of(check: Check) -> Check:
    return lambda value: isinstance(value, list) and all(map(check, value))


def map_of(check: Check) -> Check:
    return lambda value: isinstance(value, dict) and all(map(check, value.values()))


def record(value: Any, label: str, required: Mapping[str, Check],
           optional: Mapping[str, Check] | None = None) -> dict:
    optional = optional or {}
    need(isinstance(value, dict), label + ' must be an object')
    for key in required:
        need(key in value, f'{label}: missing {key}')
    for key, item in value.items():
        check = required.get(key) or optional.get(key)
        need(check, f'{label}: unknown field {key}')
        need(check(item), f'{label}: invalid {key}')
    return value


@dataclass(frozen=True)
class TokenRow:
    """One provider delta. I counts input, C cached input, O output."""
    delta_id: str
    mode: str
    arm: str
    task: str
    attempt: int
    I: int
    C: int
    O: int
    reads: int = 0
    repeats: int = 0
    checks: int = 0
    expansions: int = 0
    calls: int = 0
    verified: bool = False
    receipt: str | None = None
    target: str | None = None

    @classmethod
    def parse(cls, value: Any) -> TokenRow:
        row = cls(**record(
            value, 'token row',
            dict(delta_id=text, mode=one_of(*MODES), arm=one_of(*ARMS), task=text,
                 attempt=count, I=count, C=count, O=count),
            dict(reads=count, repeats=count, checks=count, expansions=count, calls=count,
                 verified=flag, receipt=text, target=text)))
        need(row.C <= row.I, 'token row: cached input exceeds input')
        need(not row.verified or (row.receipt and row.target),
             'token row: verified needs receipt and target')
        return row


def command(value: Any) -> bool:
    record(value, 'command', dict(argv=list_of(string), exit=lambda x: type(x) is int,
                                  wall_seconds=seconds, peak_rss_kib=count,
                                  stdout_sha256=sha256, stderr_sha256=sha256))
    return True


@dataclass(frozen=True)
class GradeReceipt:
    """A PASS receipt whose internal evidence agrees with itself."""
    fields: dict

    @classmethod
    def parse(cls, value: Any) -> GradeReceipt:
        need(isinstance(value, dict), 'receipt must be an object')
        need(value.get('status') == 'PASS', 'unsuccessful grade')
        axioms = list_of(string)
        g = record(
            value, 'receipt',
            dict(status=text, grader_sha256=sha256, started_utc=text, replay=text,
                 target=text, fc_pin=revision, mathlib=revision, toolchain=text,
                 lean_version=text, inputs=map_of(sha256), imports=list_of(text),
                 commands=list_of(command), reference_mode=one_of('upstream', 'standalone_challenge'),
                 materialized_modules=list_of(text), Reference_sha256=sha256,
                 Solution_sha256=sha256, Reference_pp_all=text, Solution_pp_all=text,
                 axioms=axioms, declaration_axioms=map_of(axioms)),
            dict(definition_hashes=map_of(sha256), warning=text))
        need(g['commands'] and all(c['exit'] == 0 and c['peak_rss_kib'] > 0
                                   for c in g['commands']), 'failed or missing commands')
        need(any(p.endswith('/Solution.lean') for p in g['inputs']), 'receipt: no Solution.lean input')
        need(g['target'] in g['declaration_axioms'], 'missing declaration axioms')
        need(g['axioms'] == g['declaration_axioms'][g['target']], 'inconsistent axioms')
        need(all(set(found) <= ALLOWED_AXIOMS for found in g['declaration_axioms'].values()),
             'unexpected axiom')
        return cls(g)

    def __getitem__(self, key: str) -> Any:
        return self.fields[key]


def evidence(value: Any) -> bool:
    need(isinstance(value, dict), 'ledger evidence must be an object')
    for item in value.values():
        need(isinstance(item, dict) and string(item.get('url')) and count(item.get('status')),
             'ledger evidence needs url and status')
    return True


@dataclass(frozen=True)
class PriorArt:
    """A reviewer's attribution record, bound to one receipt digest."""
    target: str
    claim_scope: str
    receipt_sha256: str
    credit: str
    challenge_lean_note: str
    prior_art_ledger: dict
    challenge_declarations: tuple[str, ...] = ()
    decision: str = 'HOLD'
    lane: str = 'unassigned'
    challenge_context: str = ''

    @classmethod
    def parse(cls, value: Any) -> PriorArt:
        row = record(
            value, 'prior art',
            dict(target=text, claim_scope=one_of(*SCOPES), receipt_sha256=sha256, credit=text,
                 challenge_lean_note=text, prior_art_ledger=lambda x: isinstance(x, dict)),
            dict(challenge_declarations=list_of(text), decision=one_of(*DECISIONS), lane=text,
                 challenge_context=string))
        record(row['prior_art_ledger'], 'ledger', dict.fromkeys(LEDGER_FIELDS, text),
               dict(evidence=evidence))
        return cls(**{**row, 'challenge_lean_note': row['challenge_lean_note'].strip(),
                      'challenge_declarations': tuple(row.get('challenge_declarations', ()))})


SCHEMA_TYPES = {
    'object': lambda v: isinstance(v, dict), 'array': lambda v: isinstance(v, list),
    'string': string, 'null': lambda v: v is None, 'integer': lambda v: type(v) is int,
    'number': lambda v: type(v) is int or type(v) is float and abs(v) < float('inf'),
}
SCHEMA_KEYWORDS = {'$schema', '$defs', '$ref', 'title', 'description', 'type', 'enum', 'format', 'pattern',
                   'minimum', 'minLength', 'maxLength', 'maxItems', 'items',
                   'properties', 'required', 'additionalProperties'}


def conform(value: Any, schema: dict, label: str = 'snapshot', root: dict | None = None) -> None:
    """Check value against the JSON Schema subset used here. Other keywords are errors, not no-ops."""
    root = root or schema
    need(schema.keys() <= SCHEMA_KEYWORDS, label + ': schema uses an unsupported keyword')
    if '$ref' in schema:
        return conform(value, root['$defs'][schema['$ref'].removeprefix('#/$defs/')], label, root)
    kinds = schema['type']
    kinds = kinds if isinstance(kinds, list) else [kinds]
    need(any(SCHEMA_TYPES[kind](value) for kind in kinds), f'{label}: expected {" or ".join(kinds)}')
    need('enum' not in schema or value in schema['enum'], label + ': value is not allowed')
    if isinstance(value, str):
        need(schema.get('minLength', 0) <= len(value) <= schema.get('maxLength', len(value)), label + ': bad length')
        # Patterns here are anchored. fullmatch also rejects a trailing newline, which $ would allow.
        need('pattern' not in schema or re.fullmatch(schema['pattern'], value, re.A), label + ': bad format')
        if schema.get('format') == 'date-time':
            try:
                datetime.strptime(value, '%Y-%m-%dT%H:%M:%SZ')
            except ValueError:
                raise ContractError(label + ': not a date') from None
    elif isinstance(value, list):
        need(len(value) <= schema.get('maxItems', len(value)), label + ': too many items')
        for index, item in enumerate(value):
            conform(item, schema['items'], f'{label}[{index}]', root)
    elif isinstance(value, dict):
        fields = schema['properties']
        for key in schema['required']:
            need(key in value, f'{label}: missing {key}')
        need(value.keys() <= fields.keys(), label + ': unknown field')
        for key, item in value.items():
            conform(item, fields[key], f'{label}.{key}', root)
    elif value is not None:
        need(value >= schema.get('minimum', value), label + ': below minimum')

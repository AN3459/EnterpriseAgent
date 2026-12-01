/** Standard Schema v1 RPC field combinators modeled on `grok-bot-client-source/src/shared/ipc/schema.ts`. */

export type RpcPath = readonly (string | number)[];
export type ExpectedLabel = string | undefined;

export interface CheckFailure {
  ok: false;
  path: RpcPath;
  expected: ExpectedLabel;
  received: string;
}

export type CheckResult<Value> = { ok: true; value: Value } | CheckFailure;

export interface StandardSchema<Value = unknown> {
  '~standard': {
    version: 1;
    vendor?: string;
    validate(
      value: unknown,
    ):
      | { value: Value }
      | { issues: readonly { message: string; path: RpcPath }[] }
      | PromiseLike<{ value: Value } | { issues: readonly { message: string; path: RpcPath }[] }>;
  };
}

export interface RpcField<Value> extends StandardSchema<Value> {
  expects: ExpectedLabel;
  check(value: unknown, path: RpcPath): CheckResult<Value>;
  optional?: true;
}

export type RpcFields = Record<string, RpcField<unknown>>;
export type FieldValue<Field> = Field extends RpcField<infer Value> ? Value : never;

type OptionalKeys<Fields extends RpcFields> = {
  [Key in keyof Fields]: Fields[Key] extends { optional: true } ? Key : never;
}[keyof Fields];

export type FieldsValue<Fields extends RpcFields> = {
  [Key in Exclude<keyof Fields, OptionalKeys<Fields>>]: FieldValue<Fields[Key]>;
} & { [Key in OptionalKeys<Fields>]?: FieldValue<Fields[Key]> };

export function isObjectRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function receivedKind(value: unknown): string {
  return value === null ? 'null' : Array.isArray(value) ? 'array' : typeof value;
}

export function checkFailure(
  path: RpcPath,
  expected: ExpectedLabel,
  received: unknown,
): CheckFailure {
  return { ok: false, path, expected, received: receivedKind(received) };
}

export function createRpcField<Value>(
  expects: ExpectedLabel,
  check: (value: unknown, path: RpcPath) => CheckResult<Value>,
): RpcField<Value> {
  return {
    expects,
    check,
    '~standard': {
      version: 1,
      vendor: 'dune',
      validate: (value) => {
        const result = check(value, []);
        return result.ok
          ? { value: result.value }
          : {
              issues: [
                {
                  message: `must be ${result.expected}, got ${result.received}`,
                  path: result.path,
                },
              ],
            };
      },
    },
  };
}

export function checkObjectFields<Fields extends RpcFields>(
  fields: Fields,
  input: unknown,
  path: RpcPath,
): CheckResult<FieldsValue<Fields>> {
  if (!isObjectRecord(input)) return checkFailure(path, 'object', input);
  const values: [string, unknown][] = [];
  for (const [name, field] of Object.entries(fields)) {
    const value = Object.hasOwn(input, name) ? input[name] : undefined;
    if (value === undefined && field.optional === true) continue;
    const result = field.check(value, [...path, name]);
    if (!result.ok) return result;
    values.push([name, result.value]);
  }
  return { ok: true, value: Object.fromEntries(values) as FieldsValue<Fields> };
}

export function rpcString(): RpcField<string> {
  return createRpcField('string', (value, path) =>
    typeof value === 'string' ? { ok: true, value } : checkFailure(path, 'string', value),
  );
}

export function rpcNonBlankString(): RpcField<string> {
  return createRpcField('non-blank string', (value, path) =>
    typeof value === 'string' && value.trim().length > 0
      ? { ok: true, value }
      : checkFailure(path, 'non-blank string', value),
  );
}

export function rpcNumber(): RpcField<number> {
  return createRpcField('number', (value, path) =>
    typeof value !== 'number'
      ? checkFailure(path, 'number', value)
      : Number.isFinite(value)
        ? { ok: true, value }
        : { ok: false, path, expected: 'number', received: 'non-finite number' },
  );
}

export function rpcBoolean(): RpcField<boolean> {
  return createRpcField('boolean', (value, path) =>
    typeof value === 'boolean' ? { ok: true, value } : checkFailure(path, 'boolean', value),
  );
}

export function rpcLiteral<const Value>(literal: Value): RpcField<Value> {
  const expected = JSON.stringify(literal);
  return createRpcField(expected, (value, path) =>
    value === literal ? { ok: true, value: literal } : checkFailure(path, expected, value),
  );
}

export function rpcOptional<Value>(field: RpcField<Value>): RpcField<Value> & { optional: true } {
  return { ...field, optional: true };
}

export function rpcNullable<Value>(field: RpcField<Value>): RpcField<Value | null> {
  const expected = `${field.expects} | null`;
  return createRpcField<Value | null>(expected, (value, path) => {
    if (value === null) return { ok: true, value: null };
    const result = field.check(value, path);
    return result.ok || result.path.length !== path.length
      ? result
      : { ok: false, path, expected, received: result.received };
  });
}

export function rpcUnion<const Fields extends readonly RpcField<unknown>[]>(
  ...fields: Fields
): RpcField<FieldValue<Fields[number]>> {
  const expected = [...new Set(fields.map((f) => f.expects))].join(' | ');
  return createRpcField(expected, (value, path) => {
    for (const field of fields) {
      const result = field.check(value, path);
      if (result.ok) return result as CheckResult<FieldValue<Fields[number]>>;
    }
    return checkFailure(path, expected, value);
  });
}

export function rpcEnum<const Values extends readonly string[]>(
  label: string,
  values: Values,
): RpcField<Values[number]> {
  const allowed = new Set<string>(values);
  return createRpcField(label, (value, path) =>
    typeof value === 'string' && allowed.has(value)
      ? { ok: true, value: value as Values[number] }
      : checkFailure(path, label, value),
  );
}

export function rpcArray<Value>(field: RpcField<Value>): RpcField<Value[]> {
  return createRpcField(`array of ${field.expects}`, (value, path) => {
    if (!Array.isArray(value)) return checkFailure(path, 'array', value);
    const result: Value[] = [];
    for (const [index, element] of value.entries()) {
      const checked = field.check(element, [...path, index]);
      if (!checked.ok) return checked;
      result.push(checked.value);
    }
    return { ok: true, value: result };
  });
}

export function rpcObject<Fields extends RpcFields>(fields: Fields): RpcField<FieldsValue<Fields>> {
  return createRpcField('object', (value, path) => checkObjectFields(fields, value, path));
}

export function rpcRecord<Value>(field: RpcField<Value>): RpcField<Record<string, Value>> {
  const expected = `record of ${field.expects}`;
  return createRpcField(expected, (value, path) => {
    if (!isObjectRecord(value)) return checkFailure(path, 'object', value);
    const entries: [string, Value][] = [];
    for (const [name, element] of Object.entries(value)) {
      const checked = field.check(element, [...path, name]);
      if (!checked.ok) return checked;
      entries.push([name, checked.value]);
    }
    return { ok: true, value: Object.fromEntries(entries) };
  });
}

export function rpcUnknown(): RpcField<unknown> {
  return createRpcField('unknown', (value) => ({ ok: true, value }));
}

export function isStandardSchema(value: unknown): value is StandardSchema<unknown> {
  if (typeof value !== 'object' || value === null) return false;
  const standard = (value as Record<string, unknown>)['~standard'];
  if (typeof standard !== 'object' || standard === null) return false;
  const candidate = standard as Record<string, unknown>;
  return candidate.version === 1 && typeof candidate.validate === 'function';
}

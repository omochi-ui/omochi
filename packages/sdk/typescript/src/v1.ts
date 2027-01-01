import { a2uiIdentifier } from '@omochi-ui/core/browser';
import type { WireSites } from './catalog.js';
import { DeclarationError } from './errors.js';
import type { JsonObject, JsonValue } from './types.js';

export const BASIC_V1 =
  'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';

export function componentId(key: string): string {
  if (key === 'root') return key;
  if (!key || /[\ud800-\udfff]/u.test(key))
    throw new DeclarationError('invalid component key');
  let id = 'x';
  for (const byte of new TextEncoder().encode(key))
    id += byte.toString(16).padStart(2, '0');
  return id;
}

// Omit undefined object properties before classifying an expression.
function definedEntries(value: JsonObject) {
  return Object.entries(value).filter(([, item]) => item !== undefined);
}

function isCall(
  value: JsonObject,
  keys: string[],
): value is JsonObject & { call: string; args: JsonObject } {
  return (
    Object.hasOwn(value, 'call') &&
    typeof value.call === 'string' &&
    Object.hasOwn(value, 'args') &&
    value.args !== null &&
    typeof value.args === 'object' &&
    !Array.isArray(value.args) &&
    keys.every((k) => ['call', 'args', 'returnType', 'catalogId'].includes(k))
  );
}
const strictExpressionSites = new Set([
  'binding',
  'nullable-binding',
  'binding-value',
  'call',
  'nullable-call',
  'call-value',
  'expression-object',
  'nullable-expression-object',
  'expression-value',
]);

export function expression(value: JsonValue): JsonValue {
  if (Array.isArray(value)) return value.map(expression);
  if (!value || typeof value !== 'object') return value;
  const keys = definedEntries(value).map(([key]) => key);
  if (keys.length === 1 && keys[0] === 'path' && typeof value.path === 'string')
    return { '@path': value.path };
  if (isCall(value, keys)) {
    const result: JsonObject = { '@call': value.call };
    result.args = fields(value.args);
    if (keys.includes('catalogId')) result.catalogId = value.catalogId!;
    return result;
  }
  return Object.fromEntries(
    definedEntries(value).map(([key, item]) => [
      key.startsWith('@') ? '@' + key : key,
      expression(item),
    ]),
  );
}

function fields(values: JsonObject): JsonObject {
  return Object.fromEntries(
    definedEntries(values).map(([key, value]) => [key, expression(value)]),
  );
}

const dynamic = new Set([
  'Text.text',
  'Image.url',
  'Image.description',
  'Icon.name',
  'Video.url',
  'Video.posterUrl',
  'AudioPlayer.url',
  'AudioPlayer.description',
  'Tabs.tabs.*.title',
  'Button.action.functionCall',
  'Button.action.event.userMessage',
  'Button.action.event.context.*',
  'TextField.label',
  'TextField.value',
  'TextField.placeholder',
  'CheckBox.label',
  'CheckBox.value',
  'ChoicePicker.label',
  'ChoicePicker.value',
  'ChoicePicker.options.*.label',
  'Slider.label',
  'Slider.value',
  'DateTimeInput.label',
  'DateTimeInput.value',
  'DateTimeInput.min',
  'DateTimeInput.max',
]);
const children = new Set([
  'Row.children.*',
  'Column.children.*',
  'List.children.*',
  'Row.children.componentId',
  'Column.children.componentId',
  'List.children.componentId',
  'Card.child',
  'Tabs.tabs.*.child',
  'Modal.trigger',
  'Modal.content',
  'Button.child',
]);
const common = new Set([
  '@accessibility.label',
  '@accessibility.description',
  '@accessibility.hidden',
  '@checks.*.condition',
  'accessibility.label',
  'accessibility.description',
  'accessibility.hidden',
  'checks.*.condition',
]);
export interface IndexScope {
  usesIndex: boolean;
  children: string[];
  templates: string[];
}

// A node in a template slot can also be referenced by an ordinary child ID.
// Only paths from root that never cross a template edge lack an index.
export function validateIndexScopes(scopes: Map<string, IndexScope>): void {
  // Finish a node only after both ordinary and template descendants.
  // Shared children can be revisited once their traversal is complete.
  const active = new Set<string>();
  const done = new Set<string>();
  for (const start of scopes.keys()) {
    const stack: [string, boolean][] = [[start, false]];
    while (stack.length) {
      const [id, exit] = stack.pop()!;
      if (done.has(id)) continue;
      if (exit) {
        active.delete(id);
        done.add(id);
        continue;
      }
      const scope = scopes.get(id);
      if (!scope) throw new DeclarationError('undefined child reference ' + id);
      if (active.has(id))
        throw new DeclarationError('cyclic child reference ' + id);
      active.add(id);
      stack.push([id, true]);
      for (const child of scope.children) stack.push([child, false]);
      for (const child of scope.templates) stack.push([child, false]);
    }
  }
  const pending = ['root'];
  const visited = new Set<string>();
  while (pending.length) {
    const id = pending.pop()!;
    const scope = scopes.get(id);
    if (!scope) throw new DeclarationError('undefined child reference ' + id);
    if (visited.has(id)) continue;
    visited.add(id);
    if (scope.usesIndex)
      throw new DeclarationError('@index outside a template');
    for (const child of scope.children) pending.push(child);
  }
}

function validateCalls(
  value: JsonValue,
  catalog: string,
  scope: IndexScope,
): void {
  if (!value || typeof value !== 'object') return;
  if (!Array.isArray(value) && typeof value['@call'] === 'string') {
    if ('catalogId' in value && value.catalogId !== catalog)
      throw new DeclarationError('function catalog mismatch');
    if (value['@call'] === '@index' && !('catalogId' in value)) {
      const args = value.args as JsonObject;
      const offset = args.offset;
      if (
        Object.keys(args).some((k) => k !== 'offset') ||
        ('offset' in args &&
          !Number.isFinite(offset) &&
          !(
            offset &&
            typeof offset === 'object' &&
            !Array.isArray(offset) &&
            (typeof offset['@path'] === 'string' ||
              typeof offset['@call'] === 'string')
          ))
      )
        throw new DeclarationError('invalid @index arguments');
      scope.usesIndex = true;
    } else if (!a2uiIdentifier.test(value['@call']))
      throw new DeclarationError('invalid function name');
    if (Object.keys(value.args ?? {}).some((key) => !a2uiIdentifier.test(key)))
      throw new DeclarationError('invalid argument name');
  }
  for (const item of Object.values(value)) validateCalls(item, catalog, scope);
}
export function properties(
  props: JsonObject,
  component: string,
  catalog: string,
  scope: IndexScope,
  sites: WireSites = [],
): JsonObject {
  const custom = new Map<string, string>();
  if (catalog !== BASIC_V1) {
    for (const [name, field, kind] of sites)
      if (name === component) custom.set(field, kind);
  }
  function child(value: JsonValue, template = false): JsonValue {
    if (typeof value !== 'string') return value;
    const id = componentId(value);
    (template ? scope.templates : scope.children).push(id);
    return id;
  }
  function segment(key: string) {
    return key
      .replaceAll('~', '~0')
      .replaceAll('.', '~1')
      .replaceAll('*', '~2');
  }
  function fieldPath(path: string, key: string): string {
    if (catalog === BASIC_V1 && path === 'action.event.context')
      return path + '.*';
    const exact = path + '.' + segment(key);
    const extra = path + '.~3';
    return custom.has(extra) && !custom.has(exact) ? extra : exact;
  }
  const bindingSites = [...custom]
    .filter(
      ([, kind]) =>
        strictExpressionSites.has(kind) || kind === 'check-condition',
    )
    .map(([path]) => path);
  function checkBindings(path: string, value: JsonValue): void {
    const kind = custom.get(path);
    const object =
      !!value && typeof value === 'object' && !Array.isArray(value);
    const keys = object ? definedEntries(value).map(([key]) => key) : [];
    const binding =
      object &&
      keys.length === 1 &&
      keys[0] === 'path' &&
      typeof value.path === 'string';
    const call = object && isCall(value, keys);
    if (
      call &&
      custom.get(path + '.~5') === 'check-condition' &&
      keys.includes('returnType') &&
      !['boolean', 'validationResult', 'any'].some(
        (hint) => hint === value.returnType,
      )
    ) {
      throw new DeclarationError('invalid function return type');
    }
    if (kind && strictExpressionSites.has(kind)) {
      if (!object) {
        if (
          !kind.endsWith('-value') &&
          !(value === null && kind.startsWith('nullable-'))
        )
          throw new DeclarationError('invalid expression value');
      } else if (
        binding ? kind.includes('call') : kind.includes('binding') || !call
      ) {
        throw new DeclarationError('invalid binding or function call');
      }
    }
    if (
      binding &&
      kind &&
      (kind === 'expression' || strictExpressionSites.has(kind))
    )
      return;
    if (!bindingSites.some((site) => site.startsWith(path + '.'))) return;
    const recordPath = path + '.~4';
    if (
      object &&
      !call &&
      bindingSites.some((site) => site.startsWith(recordPath + '.'))
    )
      path = recordPath;
    if (Array.isArray(value))
      for (const item of value) checkBindings(path + '.*', item);
    else if (value && typeof value === 'object') {
      const name =
        call && typeof value.call === 'string'
          ? path + '.~6.' + segment(value.call)
          : undefined;
      const selected =
        name && bindingSites.some((site) => site.startsWith(name + '.'))
          ? name
          : undefined;
      for (const [key, item] of definedEntries(value)) {
        checkBindings(fieldPath(path, key), item);
        if (selected) checkBindings(fieldPath(selected, key), item);
      }
    }
  }
  function encode(path: string, value: JsonValue): JsonValue {
    const kind = custom.get(path);
    if (
      kind === 'fields' &&
      value &&
      typeof value === 'object' &&
      !Array.isArray(value)
    ) {
      checkBindings(path, value);
      const result = fields(value);
      for (const field of Object.values(result))
        validateCalls(field, catalog, scope);
      return result;
    }
    const site = component + '.' + path;
    if (
      (common.has(path) && !custom.has(path.slice(0, path.indexOf('.')))) ||
      kind === 'expression' ||
      (kind !== undefined && strictExpressionSites.has(kind)) ||
      (catalog === BASIC_V1 && dynamic.has(site))
    ) {
      checkBindings(path, value);
      const result = expression(value);
      validateCalls(result, catalog, scope);
      return result;
    }
    if (
      (kind === 'child' || (catalog === BASIC_V1 && children.has(site))) &&
      typeof value === 'string'
    )
      return child(
        value,
        catalog === BASIC_V1 && path === 'children.componentId',
      );
    if (kind === 'children' && Array.isArray(value))
      return value.map((item) => child(item));
    if (Array.isArray(value))
      return value.map((item) => encode(path + '.*', item));
    if (value && typeof value === 'object')
      return Object.fromEntries(
        Object.entries(value).map(([key, item]) => [
          key,
          kind === 'children' && key === 'componentId'
            ? child(item, true)
            : encode(fieldPath(path, key), item),
        ]),
      );
    return value;
  }
  return Object.fromEntries(
    Object.entries(props).map(([name, value]) => {
      if (name === '@catalogId' && value !== catalog)
        throw new DeclarationError('component catalog mismatch');
      if (
        ['@accessibility', '@checks', '@metadata', '@catalogId'].includes(name)
      ) {
        const alias = name.slice(1);
        if (custom.has(alias) || props[alias] === undefined)
          return [name, encode(name, value)];
      }
      if (['id', 'component'].includes(name) || name.startsWith('@'))
        throw new DeclarationError('reserved component property ' + name);
      if (custom.has(name)) return [name, encode(segment(name), value)];
      if (name === 'catalogId' && value !== catalog)
        throw new DeclarationError('component catalog mismatch');
      return [
        ['metadata', 'accessibility', 'checks', 'catalogId'].includes(name)
          ? '@' + name
          : name,
        encode(segment(name), value),
      ];
    }),
  );
}

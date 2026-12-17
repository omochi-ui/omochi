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

export function expression(value: JsonValue): JsonValue {
  if (Array.isArray(value)) return value.map(expression);
  if (!value || typeof value !== 'object') return value;
  const keys = Object.keys(value);
  if (keys.length === 1 && keys[0] === 'path' && typeof value.path === 'string')
    return { '@path': value.path };
  if (
    Object.hasOwn(value, 'call') &&
    typeof value.call === 'string' &&
    Object.hasOwn(value, 'args') &&
    value.args !== null &&
    typeof value.args === 'object' &&
    !Array.isArray(value.args) &&
    keys.every((k) => ['call', 'args', 'returnType', 'catalogId'].includes(k))
  ) {
    const result: JsonObject = { '@call': value.call };
    result.args = fields(value.args);
    if (Object.hasOwn(value, 'catalogId')) result.catalogId = value.catalogId!;
    return result;
  }
  return Object.fromEntries(
    Object.entries(value).map(([key, item]) => [
      key.startsWith('@') ? '@' + key : key,
      expression(item),
    ]),
  );
}

function fields(values: JsonObject): JsonObject {
  return Object.fromEntries(
    Object.entries(values).map(([key, value]) => [key, expression(value)]),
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
  'accessibility.label',
  'accessibility.description',
  'accessibility.hidden',
  'checks.*.condition',
]);
function validateCalls(value: JsonValue, catalog: string): void {
  if (!value || typeof value !== 'object') return;
  if (
    !Array.isArray(value) &&
    typeof value['@call'] === 'string' &&
    'catalogId' in value &&
    value.catalogId !== catalog
  )
    throw new DeclarationError('function catalog mismatch');
  for (const item of Object.values(value)) validateCalls(item, catalog);
}
export function properties(
  props: JsonObject,
  component: string,
  catalog: string,
): JsonObject {
  function encode(path: string, value: JsonValue): JsonValue {
    const site = component + '.' + path;
    if (common.has(path) || (catalog === BASIC_V1 && dynamic.has(site))) {
      const result = expression(value);
      validateCalls(result, catalog);
      return result;
    }
    if (catalog === BASIC_V1 && children.has(site) && typeof value === 'string')
      return componentId(value);
    if (Array.isArray(value))
      return value.map((item) => encode(path + '.*', item));
    if (value && typeof value === 'object')
      return Object.fromEntries(
        Object.entries(value).map(([key, item]) => [
          key,
          encode(
            path + '.' + (path === 'action.event.context' ? '*' : key),
            item,
          ),
        ]),
      );
    return value;
  }
  return Object.fromEntries(
    Object.entries(props).map(([name, value]) => {
      if (['id', 'component'].includes(name) || name.startsWith('@'))
        throw new DeclarationError('reserved component property ' + name);
      if (name === 'catalogId' && value !== catalog)
        throw new DeclarationError('component catalog mismatch');
      return [
        ['metadata', 'accessibility', 'checks', 'catalogId'].includes(name)
          ? '@' + name
          : name,
        encode(name, value),
      ];
    }),
  );
}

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
  'accessibility.label',
  'accessibility.description',
  'accessibility.hidden',
  'checks.*.condition',
]);
function validateCalls(
  value: JsonValue,
  catalog: string,
  inTemplate: boolean,
): void {
  if (!value || typeof value !== 'object') return;
  if (
    !Array.isArray(value) &&
    typeof value['@call'] === 'string' &&
    'catalogId' in value &&
    value.catalogId !== catalog
  )
    throw new DeclarationError('function catalog mismatch');
  if (
    catalog === BASIC_V1 &&
    !Array.isArray(value) &&
    value['@call'] === 'regex' &&
    (!record(value.args) || !validPattern(value.args.pattern))
  )
    throw new DeclarationError('invalid regex check');
  if (!inTemplate && !Array.isArray(value) && value['@call'] === '@index')
    throw new DeclarationError('@index outside a template');
  for (const item of Object.values(value))
    validateCalls(item, catalog, inTemplate);
}
export function properties(
  props: JsonObject,
  component: string,
  catalog: string,
  inTemplate: boolean,
  sites: WireSites = [],
): JsonObject {
  const custom = new Map<string, string>();
  if (catalog !== BASIC_V1) {
    for (const [name, field, kind] of sites)
      if (name === component) custom.set(field, kind);
  }
  function encode(path: string, value: JsonValue, kind?: string): JsonValue {
    const site = component + '.' + path;
    if (
      common.has(path) ||
      kind === 'expression' ||
      (catalog === BASIC_V1 && dynamic.has(site))
    ) {
      const result = expression(value);
      validateCalls(result, catalog, inTemplate);
      return result;
    }
    if (
      (kind === 'child' || (catalog === BASIC_V1 && children.has(site))) &&
      typeof value === 'string'
    )
      return componentId(value);
    if (kind === 'children') {
      if (Array.isArray(value))
        return value.map((id) =>
          typeof id === 'string' ? componentId(id) : id,
        );
      if (
        value &&
        typeof value === 'object' &&
        typeof value.componentId === 'string'
      )
        return { ...value, componentId: componentId(value.componentId) };
    }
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
      if (name === '@checks' && !Object.hasOwn(props, 'checks'))
        name = 'checks';
      if (['id', 'component'].includes(name) || name.startsWith('@'))
        throw new DeclarationError('reserved component property ' + name);
      if (name === 'catalogId' && value !== catalog)
        throw new DeclarationError('component catalog mismatch');
      return [
        ['metadata', 'accessibility', 'checks', 'catalogId'].includes(name)
          ? '@' + name
          : name,
        encode(name, value, custom.get(name)),
      ];
    }),
  );
}

function record(v: JsonValue | undefined): v is JsonObject {
  return !!v && typeof v === 'object' && !Array.isArray(v);
}
function dynamicValue(v: JsonValue | undefined) {
  return (
    record(v) &&
    (typeof v['@path'] === 'string' || typeof v['@call'] === 'string')
  );
}
function validPattern(pattern: unknown): boolean {
  if (typeof pattern !== 'string' || [...pattern].length > 256) return false;
  try {
    new RegExp(pattern, 'u');
  } catch {
    return false;
  }
  // Escapes and character classes are atoms, even when they contain '+'.
  if (/\\(?:[1-9kpP])/u.test(pattern.replaceAll('\\\\', ''))) return false;
  const syntax = pattern.replace(/\\.|\[(?:\\.|[^\]\\])*\]/gu, 'x');
  return !/\(\?<|\([^)]*[*+][^)]*\)[*+{]/u.test(syntax);
}

export function basic(component: string, props: JsonObject): void {
  // Web Core rejects null expressions. A missing input resolves to null.
  if (component === 'Button') {
    const action = props.action as JsonObject | undefined;
    const event = action?.event as JsonObject | undefined;
    const context = event?.context as JsonObject | undefined;
    if (context?.input === null) delete context.input;
  }
  function extension(key: string, value: JsonValue) {
    const metadata = (props['@metadata'] ??= {}) as JsonObject;
    const extensions = (metadata.extensions ??= {}) as JsonObject;
    if (Object.hasOwn(extensions, key))
      throw new DeclarationError('duplicate extension ' + key);
    extensions[key] = value;
  }
  if (
    component === 'Text' &&
    typeof props.variant === 'string' &&
    /^h[1-5]$/.test(props.variant)
  ) {
    extension('omochiHeading', props.variant);
    delete props.variant;
  }
  if (component === 'List' && props.listStyle !== undefined) {
    extension('omochiListStyle', props.listStyle);
    delete props.listStyle;
  }
  if (component === 'TextField') {
    if (props.value == null)
      throw new DeclarationError('TextField requires value');
    if (props.validationRegexp !== undefined) {
      const checks = (props['@checks'] ??= []);
      if (
        !Array.isArray(checks) ||
        typeof props.validationRegexp !== 'string' ||
        !validPattern(props.validationRegexp)
      )
        throw new DeclarationError('invalid TextField check');
      checks.push({
        condition: {
          '@call': 'regex',
          args: {
            value: structuredClone(props.value),
            pattern: props.validationRegexp,
          },
        },
      });
      delete props.validationRegexp;
    }
  }
  delete props.isValid;
  delete props.validationErrors;

  if (
    '@checks' in props &&
    ![
      'Button',
      'TextField',
      'CheckBox',
      'ChoicePicker',
      'Slider',
      'DateTimeInput',
    ].includes(component)
  )
    throw new DeclarationError('component does not support checks');
  const access = Object.hasOwn(props, '@accessibility')
    ? props['@accessibility']
    : {};
  if (
    !record(access) ||
    Object.entries(access).some(([k, v]) =>
      k === 'live'
        ? typeof v !== 'string' || !['off', 'polite', 'assertive'].includes(v)
        : !dynamicValue(v) &&
          typeof v !== (k === 'hidden' ? 'boolean' : 'string'),
    )
  )
    throw new DeclarationError('invalid accessibility');
  for (const key of ['enableDate', 'enableTime', 'filterable'])
    if (key in props && typeof props[key] !== 'boolean')
      throw new DeclarationError('invalid boolean');
}
export function validateChecks(props: JsonObject): void {
  const checks = props['@checks'];
  if (
    checks !== undefined &&
    (!Array.isArray(checks) ||
      checks.some(
        (c) =>
          !record(c) ||
          !dynamicValue(c.condition) ||
          ('message' in c && typeof c.message !== 'string') ||
          Object.keys(c).some((k) => k !== 'message' && k !== 'condition'),
      ))
  )
    throw new DeclarationError('invalid check');
}

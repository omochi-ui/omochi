import { checkResultHints } from './catalog.js';
import { a2uiIdentifier, validCheckPattern } from '@omochi-ui/core/browser';
import type { WireSites } from './catalog.js';
import { DeclarationError, ProtocolError } from './errors.js';
import { BASIC_CATALOG } from './catalog.js';
import type { JsonObject, JsonValue, NodeIR } from './types.js';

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

// Public options may explicitly contain undefined. Omit only object
// properties just as JSON does, before classifying bindings and checks.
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

function hasInvalidCall(
  value: JsonValue,
  catalog: string,
  action = false,
): boolean {
  if (!value || typeof value !== 'object') return false;
  if (
    !Array.isArray(value) &&
    isCall(
      value,
      definedEntries(value).map(([k]) => k),
    )
  ) {
    if (
      !action &&
      (value.returnType === 'void' ||
        (catalog === BASIC_V1 && value.call === 'openUrl'))
    )
      return true;
    if (
      value.call === 'omochiMergeObjects' &&
      (!Array.isArray(value.args.objects) ||
        value.args.objects.some((item) => invalidCheckHint(item, 'object')))
    )
      return true;
    value = value.args;
  }
  return Object.values(value).some((item) => hasInvalidCall(item, catalog));
}

export function expression(value: JsonValue, scope?: IndexScope): JsonValue {
  if (Array.isArray(value)) return value.map((item) => expression(item, scope));
  if (!value || typeof value !== 'object') return value;
  const entries = definedEntries(value);
  const keys = entries.map(([key]) => key);
  if (keys.length === 1 && keys[0] === 'path' && typeof value.path === 'string')
    return { '@path': value.path };
  if (isCall(value, keys)) {
    if (scope && value.call === 'omochiMergeObjects') scope.needsMerge = true;
    const result: JsonObject = { '@call': value.call };
    result.args = fields(value.args, scope);
    if (keys.includes('catalogId')) result.catalogId = value.catalogId!;
    return result;
  }
  return Object.fromEntries(
    entries.map(([key, item]) => [
      key.startsWith('@') ? '@' + key : key,
      expression(item, scope),
    ]),
  );
}

function fields(values: JsonObject, scope?: IndexScope): JsonObject {
  return Object.fromEntries(
    definedEntries(values).map(([key, value]) => [
      key,
      expression(value, scope),
    ]),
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
  needsMerge?: boolean;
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
  if (
    catalog === BASIC_V1 &&
    !Array.isArray(value) &&
    value['@call'] === 'regex' &&
    (!record(value.args) || !validCheckPattern(value.args.pattern))
  )
    throw new DeclarationError('invalid regex check');
  for (const item of Object.values(value)) validateCalls(item, catalog, scope);
}

// Basic formatters and @index may supply arguments, but the condition itself
// must return a boolean or validation result regardless of IR hints.
const nonConditionCalls = new Set([
  'formatString',
  'formatNumber',
  'formatCurrency',
  'formatDate',
  'pluralize',
]);

const conditionCalls = new Set([
  'and',
  'or',
  'not',
  'required',
  'regex',
  'length',
  'numeric',
  'email',
  'omochiMergeObjects',
]);

// Check extension hints before expression() strips returnType. Only a
// shallow merge contributes keys to this particular validation result.
function invalidCheckHint(
  value: JsonValue | undefined,
  role: 'condition' | 'source' | 'valid' | 'object' = 'condition',
): boolean {
  if (!record(value)) return role === 'source' || role === 'object';
  if (
    !isCall(
      value,
      definedEntries(value).map(([key]) => key),
    )
  )
    return role === 'source' && invalidCheckHint(value.valid, 'valid');
  if (value.call === 'omochiMergeObjects')
    return (
      role !== 'object' &&
      (role === 'valid' ||
        (Array.isArray(value.args.objects) &&
          value.args.objects.some((item) => invalidCheckHint(item, 'source'))))
    );
  const hint = value.call === '@index' ? 'number' : value.returnType;
  if (role === 'object')
    return (
      hint === 'string' ||
      hint === 'number' ||
      hint === 'array' ||
      hint === 'boolean'
    );
  if (conditionCalls.has(value.call)) return false;
  return (
    hint === 'number' ||
    hint === 'string' ||
    hint === 'array' ||
    (role === 'source' && hint === 'boolean') ||
    (role === 'valid' && (hint === 'object' || hint === 'validationResult'))
  );
}

// Only direct operands supply keys. A binding or extension is resolved at runtime.
function maySupplyValid(value: JsonValue): boolean {
  if (!record(value)) return false;
  const keys = definedEntries(value).map(([key]) => key);
  if (isCall(value, keys))
    return (
      value.call !== 'omochiMergeObjects' ||
      (Array.isArray(value.args.objects) &&
        value.args.objects.some(maySupplyValid))
    );
  return (
    keys.includes('valid') ||
    (keys.length === 1 && typeof value.path === 'string')
  );
}

function validateCheckCall(value: JsonValue, catalog: string): void {
  if (
    record(value) &&
    typeof value.call === 'string' &&
    (value.call === '@index' ||
      (value.call === 'omochiMergeObjects' && !maySupplyValid(value)) ||
      (value.returnType !== undefined &&
        !checkResultHints.some((hint) => hint === value.returnType) &&
        !(
          value.call === 'omochiMergeObjects' && value.returnType === 'object'
        )) ||
      (catalog === BASIC_V1 &&
        (nonConditionCalls.has(value.call) || invalidCheckHint(value))))
  )
    throw new DeclarationError('invalid check condition return type');
}

// The builder is version independent. Visit the very same expression sites as
// the encoder without imposing 1.0 validation on a legacy declaration.
export function usesObjectMerge(
  node: NodeIR,
  catalog: string,
  sites?: WireSites,
): boolean {
  const scope: IndexScope = { usesIndex: false, children: [], templates: [] };
  const pending = [node];
  while (pending.length) {
    const current = pending.pop()!;
    properties(
      current.props,
      current,
      catalog === BASIC_CATALOG.id ? BASIC_V1 : catalog,
      scope,
      sites,
      true,
    );
    if (scope.needsMerge) return true;
    for (const slot of current.slots ?? []) pending.push(...slot.nodes);
  }
  return false;
}

export function properties(
  props: JsonObject,
  node: NodeIR,
  catalog: string,
  scope: IndexScope,
  sites: WireSites = [],
  capabilitiesOnly = false,
): JsonObject {
  const { component } = node;
  const custom = new Map<string, string>();
  if (catalog !== BASIC_V1) {
    for (const [name, field, kind] of sites)
      if (name === component) custom.set(field, kind);
    // IR v2 carries no builder metadata. UI.button owns a single Text
    // label slot keyed by its button, unlike a raw catalog property.
    const [label] = node.slots ?? [];
    if (
      component === 'Button' &&
      node.slots?.length === 1 &&
      label?.path === '/child' &&
      label.kind === 'single' &&
      label.nodes.length === 1 &&
      label.nodes[0]?.component === 'Text' &&
      label.nodes[0].key === node.key + ':label' &&
      !custom.has('action.event.context')
    )
      custom.set('action.event.context', 'fields');
  }
  function child(value: JsonValue, template = false): JsonValue {
    if (capabilitiesOnly || typeof value !== 'string') return value;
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
    if (call && custom.get(path + '.~5') === 'check-condition')
      validateCheckCall(value, catalog);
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
      if (
        !capabilitiesOnly &&
        Object.values(value).some((item) => hasInvalidCall(item, catalog))
      )
        throw new DeclarationError('invalid call in action context');
      if (!capabilitiesOnly) checkBindings(path, value);
      const result = fields(value, scope);
      if (capabilitiesOnly) return result;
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
      if (capabilitiesOnly) return expression(value, scope);
      if (
        path === '@checks.*.condition' ||
        (path === 'checks.*.condition' && !custom.has('checks'))
      )
        validateCheckCall(value, catalog);
      // Generated Action sites pair functionCall with an event context.
      const action =
        catalog === BASIC_V1
          ? site === 'Button.action.functionCall'
          : path.endsWith('.functionCall') &&
            custom.get(
              path.slice(0, -'.functionCall'.length) + '.event.context',
            ) === 'fields';
      if (
        catalog === BASIC_V1 &&
        value &&
        typeof value === 'object' &&
        !Array.isArray(value) &&
        isCall(
          value,
          definedEntries(value).map(([key]) => key),
        )
      ) {
        const hint = value.returnType;
        if (
          (site === 'Slider.value' &&
            (hint === 'boolean' ||
              hint === 'object' ||
              hint === 'validationResult' ||
              hint === 'array')) ||
          (site === 'ChoicePicker.value' &&
            (hint === 'boolean' ||
              hint === 'object' ||
              hint === 'validationResult' ||
              hint === 'number' ||
              hint === 'string'))
        )
          throw new DeclarationError('invalid function return type');
      }
      if (hasInvalidCall(value, catalog, action))
        throw new DeclarationError('invalid expression call');
      checkBindings(path, value);
      const result = expression(value, scope);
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
        definedEntries(value).map(([key, item]) => [
          key,
          kind === 'children' && key === 'componentId'
            ? child(item, true)
            : encode(fieldPath(path, key), item),
        ]),
      );
    return value;
  }
  if (capabilitiesOnly) {
    for (const [name, value] of definedEntries(props))
      encode(segment(name), value);
    return props;
  }
  return Object.fromEntries(
    definedEntries(props).map(([name, value]) => {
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

function record(v: JsonValue | undefined): v is JsonObject {
  return !!v && typeof v === 'object' && !Array.isArray(v);
}
function validMetadata(v: JsonValue | undefined) {
  return (
    record(v) &&
    Object.keys(v).every((k) => k === 'extensions') &&
    (!('extensions' in v) ||
      (record(v.extensions) &&
        Object.keys(v.extensions).every((k) =>
          /^[\p{XID_Start}_]\p{XID_Continue}*$/u.test(k),
        )))
  );
}
function dynamicValue(v: JsonValue | undefined) {
  return (
    record(v) &&
    (typeof v['@path'] === 'string' || typeof v['@call'] === 'string')
  );
}
export function validateClient(
  message: JsonObject,
  views: ReadonlyMap<string, unknown>,
  catalog: string,
): void {
  const invalid = () => new ProtocolError('invalid A2UI 1.0 client message');
  const payload = message.action ?? message.error;
  if (
    Object.keys(message).length !== 2 ||
    !payload ||
    typeof payload !== 'object' ||
    Array.isArray(payload) ||
    typeof payload.surfaceId !== 'string'
  )
    throw invalid();
  if (Object.hasOwn(message, 'error')) {
    if (
      typeof payload.code !== 'string' ||
      typeof payload.message !== 'string' ||
      'functionCallId' in payload
    )
      throw invalid();
    if (
      ['VALIDATION_FAILED', 'UNALLOWED_PARENT', 'UNALLOWED_CHILD'].includes(
        payload.code,
      ) &&
      (typeof payload.path !== 'string' || Object.keys(payload).length !== 4)
    )
      throw invalid();
    return;
  }
  if (
    !views.has(payload.surfaceId) ||
    ['name', 'sourceComponentId', 'timestamp'].some(
      (key) => typeof payload[key] !== 'string',
    ) ||
    !payload.context ||
    typeof payload.context !== 'object' ||
    Array.isArray(payload.context)
  )
    throw invalid();
  if (
    Object.keys(payload).some(
      (key) =>
        ![
          'name',
          'surfaceId',
          'sourceComponentId',
          'timestamp',
          'context',
          'userMessage',
          'catalogId',
          'metadata',
        ].includes(key),
    )
  )
    throw invalid();
  if (
    ('metadata' in payload && !validMetadata(payload.metadata)) ||
    ('catalogId' in payload && payload.catalogId !== catalog) ||
    ('userMessage' in payload && typeof payload.userMessage !== 'string')
  )
    throw invalid();
}

export function basic(component: string, props: JsonObject): void {
  function extension(key: string, value: JsonValue) {
    if (!Object.hasOwn(props, '@metadata')) props['@metadata'] = {};
    const metadata = props['@metadata'];
    if (!record(metadata)) throw new DeclarationError('invalid metadata');
    if (!Object.hasOwn(metadata, 'extensions')) metadata.extensions = {};
    const extensions = metadata.extensions;
    if (!record(extensions))
      throw new DeclarationError('invalid metadata extensions');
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
  const { value } = props;
  if (
    value !== undefined &&
    !dynamicValue(value) &&
    ((['TextField', 'DateTimeInput'].includes(component) &&
      typeof value !== 'string') ||
      (component === 'CheckBox' && typeof value !== 'boolean') ||
      (component === 'Slider' &&
        (typeof value !== 'number' || !Number.isFinite(value))) ||
      (component === 'ChoicePicker' &&
        !(
          Array.isArray(value) &&
          value.every((item) => typeof item === 'string')
        )))
  )
    throw new DeclarationError('invalid ' + component + ' value');
  if (component === 'TextField') {
    if (props.value == null)
      throw new DeclarationError('TextField requires value');
    if (props.validationRegexp !== undefined) {
      if (props['@checks'] === undefined) props['@checks'] = [];
      const checks = props['@checks'];
      if (
        !record(props.value) ||
        typeof props.value['@path'] !== 'string' ||
        !Array.isArray(checks) ||
        typeof props.validationRegexp !== 'string' ||
        !validCheckPattern(props.validationRegexp)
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
  if ('isValid' in props || 'validationErrors' in props) {
    const { validationErrors: errors = [] } = props;
    if (props['@checks'] === undefined) props['@checks'] = [];
    const checks = props['@checks'];
    if (
      !Array.isArray(errors) ||
      Array.from(errors).some((error) => typeof error !== 'string') ||
      !Array.isArray(checks)
    )
      throw new DeclarationError(
        'invalid validationErrors, use checks instead',
      );
    const { isValid: valid = errors.length === 0 } = props;
    if (typeof valid !== 'boolean' || (valid && errors.length))
      throw new DeclarationError(
        'invalid isValid/validationErrors, use checks instead',
      );
    const condition = { '@call': 'not', args: { value: !valid } };
    if (errors.length)
      for (const message of errors) checks.push({ condition, message });
    else checks.push({ condition });
    delete props.isValid;
    delete props.validationErrors;
  }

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
    Object.entries(access).some(
      ([k, v]) =>
        !['label', 'description', 'live', 'hidden'].includes(k) ||
        (k === 'live'
          ? typeof v !== 'string' || !['off', 'polite', 'assertive'].includes(v)
          : !dynamicValue(v) &&
            typeof v !== (k === 'hidden' ? 'boolean' : 'string')),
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

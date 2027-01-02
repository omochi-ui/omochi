import {
  a2uiIdentifier,
  basicCallKind,
  basicArgumentRole,
  isNonConditionCall,
  validCheckPattern,
  validIndex,
} from '@omochi-ui/core/browser';
import { checkResultHints, type WireSites } from './catalog.js';
import { DeclarationError } from './errors.js';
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

// A computed template or an embedded call can read any draft. Use the
// existing whole-model dependency when no single pointer describes it.
function formatPaths(value: JsonValue | undefined): string[] {
  if (typeof value !== 'string') return ['/'];
  const paths: string[] = [];
  for (const part of value.replaceAll('\\${', '').split('${').slice(1)) {
    const end = part.indexOf('}');
    const path = part.slice(0, end).trim();
    if (end < 0) return ['/'];
    // Only flat Basic calls with named path arguments have a known read set.
    if (path.endsWith(')')) {
      const open = path.indexOf('(');
      const name = path.slice(0, open);
      if (open < 1 || name === 'formatString' || !basicCallKind(name))
        return ['/'];
      for (const arg of path.slice(open + 1, -1).split(',')) {
        const colon = arg.indexOf(':');
        if (colon < 1 || !a2uiIdentifier.test(arg.slice(0, colon).trim()))
          return ['/'];
        paths.push(arg.slice(colon + 1).trim());
      }
    } else paths.push(path);
  }
  for (const path of paths) {
    // A valid first character lets the pinned table check the remaining
    // non-separators as XID_Continue, just as in the Python SDK.
    if (!path || !a2uiIdentifier.test('_' + path.replace(/[./-]/g, '')))
      return ['/'];
  }
  return paths;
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

export function expression(
  value: JsonValue,
  scope?: IndexScope,
  onPress = false,
): JsonValue {
  if (Array.isArray(value))
    return value.map((v) => expression(v, scope, onPress));
  if (!value || typeof value !== 'object') return value;
  const entries = definedEntries(value);
  const keys = entries.map(([key]) => key);
  if (
    keys.length === 1 &&
    keys[0] === 'path' &&
    typeof value.path === 'string'
  ) {
    if (onPress) scope?.submitted.push(value.path);
    return { '@path': value.path };
  }
  if (isCall(value, keys)) {
    if (scope && value.call === 'omochiMergeObjects') scope.needsMerge = true;
    const result: JsonObject = { '@call': value.call };
    if (onPress && scope && value.call === 'formatString')
      for (const path of formatPaths(value.args.value))
        scope.submitted.push(path);
    result.args = fields(value.args, scope, onPress);
    if (keys.includes('catalogId')) result.catalogId = value.catalogId!;
    if (
      scope?.projectHints &&
      value.call === 'omochiMergeObjects' &&
      Array.isArray(value.args.objects)
    ) {
      // Include guaranteed keys at their own merge, retaining all argument reads.
      for (const source of value.args.objects)
        if (
          record(source) &&
          isCall(
            source,
            definedEntries(source).map(([key]) => key),
          ) &&
          scope.projectHints(source.call) &&
          source.returnType === 'validationResult'
        )
          (result.args.objects as JsonValue[]).push({ valid: true });
    }
    return result;
  }
  return Object.fromEntries(
    entries.map(([key, item]) => [
      key.startsWith('@') ? '@' + key : key,
      expression(item, scope, onPress),
    ]),
  );
}

function fields(
  values: JsonObject,
  scope?: IndexScope,
  onPress = false,
): JsonObject {
  return Object.fromEntries(
    definedEntries(values).map(([key, value]) => [
      key,
      expression(value, scope, onPress),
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
  binding?: string;
  submitted: string[];
  rejectsRootCheck?: boolean;
  hintedChecks?: JsonObject[];
  projectHints?: (name: string) => boolean;
  providers?: number;
  needsMerge?: boolean;
  children: string[];
  templates: [string, string][];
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
      for (const [child] of scope.templates) stack.push([child, false]);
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
    if (scope.rejectsRootCheck)
      throw new DeclarationError('invalid root check condition');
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
      if (!validIndex(value))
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

type Role =
  | 'action'
  | 'value'
  | 'condition'
  | 'boolean'
  | 'source'
  | 'object'
  | 'valid'
  | 'length'
  | 'number'
  | 'numberOrString'
  | 'array'
  | 'url';

// Distinguish arbitrary object sources from validation result sources.
function validateHints(
  value: JsonValue,
  catalog: string,
  scope: IndexScope,
  role: Role = 'value',
): void {
  if ((role === 'object' || role === 'source') && !record(value))
    throw new DeclarationError('invalid merge operand');
  if (Array.isArray(value)) {
    for (const item of value) validateHints(item, catalog, scope);
    return;
  }
  if (!record(value)) return;
  const entries = definedEntries(value);
  if (
    !isCall(
      value,
      entries.map(([key]) => key),
    )
  ) {
    for (const [key, item] of entries)
      validateHints(
        item,
        catalog,
        scope,
        role === 'source' && key === 'valid' ? 'valid' : 'value',
      );
    return;
  }
  const { call: name, args, returnType } = value;
  if (
    role !== 'action' &&
    (returnType === 'void' || (catalog === BASIC_V1 && name === 'openUrl'))
  )
    throw new DeclarationError('void call outside Action.functionCall');
  if (
    role === 'condition' &&
    returnType !== undefined &&
    !checkResultHints.some((hint) => hint === returnType) &&
    !(name === 'omochiMergeObjects' && returnType === 'object')
  )
    throw new DeclarationError('invalid function return type');
  if (name === 'omochiMergeObjects') {
    if (Object.keys(args).length !== 1 || !Array.isArray(args.objects))
      throw new DeclarationError('invalid merge objects arguments');
    const sourceRole =
      role === 'condition' ||
      role === 'source' ||
      (catalog === BASIC_V1 && role === 'boolean')
        ? 'source'
        : 'object';
    for (const source of args.objects)
      validateHints(source, catalog, scope, sourceRole);
    return;
  }
  for (const [key, item] of Object.entries(args)) {
    const expected =
      catalog === BASIC_V1 || name === '@index'
        ? basicArgumentRole(name, key)
        : 'value';
    if (expected === 'boolean' && key === 'values' && Array.isArray(item)) {
      for (const operand of item)
        validateHints(operand, catalog, scope, 'boolean');
    } else validateHints(item, catalog, scope, expected);
  }
  if (name !== '@index' && catalog === BASIC_V1 && basicCallKind(name)) return;
  const hint = name === '@index' ? 'number' : returnType;
  const source = role === 'source' || role === 'object';
  if (
    (role === 'url' &&
      hint !== undefined &&
      hint !== 'string' &&
      hint !== 'any') ||
    (role === 'number' && hint === 'string') ||
    ((role === 'number' || role === 'numberOrString') &&
      (hint === 'boolean' ||
        hint === 'object' ||
        hint === 'validationResult' ||
        hint === 'array')) ||
    (role === 'array' &&
      (hint === 'boolean' ||
        hint === 'object' ||
        hint === 'validationResult' ||
        hint === 'number' ||
        hint === 'string')) ||
    ((role === 'condition' || source || role === 'valid') &&
      (hint === 'string' || hint === 'number' || hint === 'array')) ||
    (source && hint === 'boolean') ||
    (role === 'valid' && (hint === 'object' || hint === 'validationResult')) ||
    (role === 'length' &&
      (hint === 'number' ||
        hint === 'boolean' ||
        hint === 'object' ||
        hint === 'validationResult'))
  )
    throw new DeclarationError('invalid function return type');
  if (
    (role === 'source' || (catalog === BASIC_V1 && role === 'object')) &&
    hint === 'validationResult'
  )
    scope.providers = (scope.providers ?? 0) + 1;
}

function validateCheckCall(
  value: JsonValue,
  catalog: string,
  scope: IndexScope,
): void {
  if (
    record(value) &&
    isNonConditionCall(value['@call'], value.args, {
      basic: catalog === BASIC_V1,
    })
  )
    throw new DeclarationError('invalid check condition return type');
  if (
    record(value) &&
    isNonConditionCall(value['@call'], value.args, {
      atRoot: true,
      basic: catalog === BASIC_V1,
    })
  )
    scope.rejectsRootCheck = true;
}

// Infer requirements at the encoder's expression sites before wire validation.
export function usesObjectMerge(
  node: NodeIR,
  catalog: string,
  sites?: WireSites,
): boolean {
  const scope: IndexScope = {
    usesIndex: false,
    submitted: [],
    children: [],
    templates: [],
  };
  const pending = [node];
  while (pending.length) {
    const current = pending.pop()!;
    properties(current.props, current, catalog, scope, sites, true);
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
  function child(value: JsonValue, template?: string): JsonValue {
    if (capabilitiesOnly || typeof value !== 'string') return value;
    const id = componentId(value);
    if (template === undefined) scope.children.push(id);
    else scope.templates.push([id, template]);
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
    if (call && custom.get(path + '.~5') === 'check-condition') {
      const check: IndexScope = {
        usesIndex: false,
        children: [],
        templates: [],
        submitted: [],
      };
      validateHints(value, catalog, check, 'condition');
      if (check.providers)
        check.projectHints = (name) =>
          catalog === BASIC_V1
            ? !basicCallKind(name)
            : name !== 'omochiMergeObjects';
      validateCheckCall(expression(value, check), catalog, scope);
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
      if (!capabilitiesOnly)
        for (const item of Object.values(value))
          validateHints(item, catalog, scope);
      if (!capabilitiesOnly) checkBindings(path, value);
      const result = fields(value, scope, !capabilitiesOnly);
      if (capabilitiesOnly) return result;
      for (const field of Object.values(result))
        validateCalls(field, catalog, scope);
      return result;
    }
    const site = component + '.' + path;
    const commonExpression =
      common.has(path) && !custom.has(path.slice(0, path.indexOf('.')));
    if (
      commonExpression ||
      kind === 'expression' ||
      (kind !== undefined && strictExpressionSites.has(kind)) ||
      (catalog === BASIC_V1 && dynamic.has(site))
    ) {
      if (capabilitiesOnly) return expression(value, scope);
      // Only generated Action sites pair these names with a context.
      const inAction = (suffix: string) =>
        catalog === BASIC_V1
          ? site === 'Button.action' + suffix
          : path.endsWith(suffix) &&
            custom.get(path.slice(0, -suffix.length) + '.event.context') ===
              'fields';
      const action = inAction('.functionCall');
      const check =
        custom.get(path + '.~5') === 'check-condition' ||
        path === '@checks.*.condition' ||
        (path === 'checks.*.condition' && !custom.has('checks'));
      let role: Role = 'value';
      if (action) role = 'action';
      else if (check) role = 'condition';
      else if (
        site === 'CheckBox.value' ||
        path === '@accessibility.hidden' ||
        path === 'accessibility.hidden'
      )
        role = 'boolean';
      else if (catalog === BASIC_V1 && site === 'Slider.value') role = 'number';
      else if (catalog === BASIC_V1 && site === 'ChoicePicker.value')
        role = 'array';
      const before = scope.providers;
      validateHints(value, catalog, scope, role);
      let projected: JsonObject | undefined;
      if (before !== scope.providers) {
        const projection: IndexScope = {
          usesIndex: false,
          children: [],
          templates: [],
          submitted: [],
          projectHints: (name) =>
            catalog === BASIC_V1
              ? !basicCallKind(name)
              : name !== 'omochiMergeObjects',
        };
        projected = expression(value, projection) as JsonObject;
        // A merge in an ordinary argument needs unique keys but need not supply valid.
        if (catalog === BASIC_V1)
          (scope.hintedChecks ??= []).push(
            role === 'condition' || role === 'boolean'
              ? projected
              : {
                  '@call': 'omochiMergeObjects',
                  args: { objects: [{ valid: true, expression: projected }] },
                },
          );
      }
      checkBindings(path, value);
      const result = expression(
        value,
        scope,
        catalog === BASIC_V1 ||
          commonExpression ||
          action ||
          inAction('.event.userMessage'),
      );
      if (
        path === 'value' &&
        result &&
        typeof result === 'object' &&
        !Array.isArray(result) &&
        typeof result['@path'] === 'string'
      )
        scope.binding = result['@path'];
      if (check) validateCheckCall(projected ?? result, catalog, scope);
      validateCalls(result, catalog, scope);
      return result;
    }
    if (
      (kind === 'child' || (catalog === BASIC_V1 && children.has(site))) &&
      typeof value === 'string'
    )
      return child(value);
    const childList =
      kind === 'children' ||
      (catalog === BASIC_V1 &&
        ['Row.children', 'Column.children', 'List.children'].includes(site));
    if (childList && Array.isArray(value))
      return value.map((item) => child(item));
    if (Array.isArray(value))
      return value.map((item) => encode(path + '.*', item));
    if (value && typeof value === 'object')
      return Object.fromEntries(
        definedEntries(value).map(([key, item]) => [
          key,
          childList && key === 'componentId'
            ? child(item, typeof value.path === 'string' ? value.path : '')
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
  const providers = scope.providers;
  const encoded = Object.fromEntries(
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
  if (
    providers !== scope.providers &&
    catalog === BASIC_V1 &&
    component === 'Button' &&
    record(props.action) &&
    record(props.action.event)
  ) {
    const { context, userMessage } = props.action.event;
    const projection: IndexScope = {
      usesIndex: false,
      children: [],
      templates: [],
      submitted: [],
      projectHints: (name) => !basicCallKind(name),
    };
    const values = record(context)
      ? definedEntries(context).map(([, value]) =>
          expression(value, projection),
        )
      : [];
    if (
      record(userMessage) &&
      isCall(
        userMessage,
        definedEntries(userMessage).map(([key]) => key),
      )
    )
      values.push(expression(userMessage, projection));
    (scope.hintedChecks ??= []).push({
      '@call': 'omochiMergeObjects',
      args: { objects: [{ valid: true, values }] },
    });
  }
  return encoded;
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

export function basic(component: string, props: JsonObject): void {
  // Web Core rejects null expressions. A missing input resolves to null.
  if (component === 'Button') {
    const action = props.action as JsonObject | undefined;
    const event = action?.event as JsonObject | undefined;
    const context = event?.context as JsonObject | undefined;
    if (context?.input === null) delete context.input;
  }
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

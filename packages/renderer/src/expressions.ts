import { ExpressionParser } from '@a2ui/web_core';
import { basicCatalog as synchronousBasic } from '@a2ui/web_core/catalogs/basic/v1';
import { templateIndex } from './templates.js';
import { draftsFor } from './drafts.js';
import {
  createFunctionImplementation,
  isSignal,
  peekValue,
  type DataContext,
  type ComponentModel,
} from '@a2ui/web_core';
import { z } from 'zod';

const depthError = Symbol('action input exceeds maximum expression depth');
function checkExpressionDepth(depth: number): void {
  if (depth > 100) throw new Error(depthError.description);
}

/** The 1.0 binder has already resolved the action by dispatch time. Walk only
 * its declared input syntax, counting a call's arguments as its children. */
function assertInputExpressionDepth(value: unknown, depth = 0): void {
  checkExpressionDepth(depth);
  if (!value || typeof value !== 'object' || '@path' in value) return;
  const children =
    '@call' in value ? ('args' in value ? value.args : undefined) : value;
  if (children && typeof children === 'object')
    for (const item of Object.values(children))
      assertInputExpressionDepth(item, depth + 1);
}

// The binder resolves event fields in order and may await a catalog call.
// Capture a private, non-JSON marker before evaluating those expressions.
class ActionVersion {
  constructor(
    readonly current: () => boolean,
    readonly shifted: number,
    readonly button: number,
    readonly mount?: number,
  ) {}
}

export const actionVersion = createFunctionImplementation(
  {
    name: 'omochiActionVersion',
    returnType: 'any',
    schema: z.object({
      shifted: z.number(),
      button: z.number(),
      mount: z.number(),
      reads: z.array(z.string().nullable()),
      templates: z.array(z.string()),
      interpolated: z.array(z.string()),
    }),
  },
  ({ shifted, button, mount, reads, templates, interpolated }, context) => {
    const inputs = new Set<string | null>();
    // Reading a format string can reveal another format binding. Follow
    // each binding once, resolving it against the row at click time.
    const pending = new Set(templates);
    for (const text of interpolated)
      interpolationReads(text, inputs, pending, context);
    for (const path of pending)
      interpolationReads(
        context.dataModel.get(context.resolvePath(path)),
        inputs,
        pending,
        context,
      );
    // Web Core turns failed interpolation into an empty string. Capture
    // missing bindings before that coercion, afresh for each click.
    const resolved = [...inputs].every(
      (path) =>
        path === null ||
        context.dataModel.get(context.resolvePath(path)) !== undefined,
    );
    return new ActionVersion(
      resolved
        ? draftsFor(context.dataModel).capture(context, [...inputs, ...reads])
        : () => false,
      shifted,
      button,
      context.path === '/' ? undefined : mount,
    );
  },
);

let nextButton = 0;
// Give subsequent clicks a new stamp while retaining the old stamp
// inside closures already handed to the host.
export function renewButtons(components: Iterable<ComponentModel>) {
  for (const component of components) {
    if (component.type !== 'Button') continue;
    const { action } = component.properties;
    const event = action?.event;
    const marker = event?.context?.[0];
    if (marker?.['@call'] !== actionVersion.name || !marker.args?.button)
      continue;
    const next = { ...marker, args: { ...marker.args, mount: ++nextButton } };
    component.properties = {
      ...component.properties,
      action: {
        ...action,
        event: {
          ...event,
          context: { ...event.context, 0: next },
        },
      },
    };
  }
}

function pureTemplate(value: unknown): boolean {
  if (!value || typeof value !== 'object' || 'path' in value) return true;
  if (
    !('call' in value) ||
    (value.call !== 'formatString' && value.call !== 'pluralize')
  )
    return false;
  return (
    'args' in value &&
    !!value.args &&
    typeof value.args === 'object' &&
    Object.values(value.args).every(pureTemplate)
  );
}

function interpolationReads(
  value: unknown,
  reads: Set<string | null>,
  templates: Set<string>,
  context: DataContext,
  depth = 0,
) {
  if (value && typeof value === 'object') {
    const path =
      '@path' in value
        ? value['@path']
        : 'path' in value
          ? value.path
          : undefined;
    if (typeof path === 'string') {
      templates.add(path);
      return;
    }
  }
  if (typeof value !== 'string') {
    reads.add(null);
    return;
  }
  // Parse the same expression grammar as Web Core, including nested calls
  // and quoted arguments. Only bindings actually read from the row model.
  function visit(part: unknown) {
    if (!part || typeof part !== 'object') return;
    if ('path' in part && typeof part.path === 'string') reads.add(part.path);
    else if ('args' in part && part.args && typeof part.args === 'object') {
      if (
        'call' in part &&
        part.call === 'formatString' &&
        'value' in part.args
      ) {
        const source = part.args.value;
        // Only evaluate pure template producers. A custom function must not
        // run a second time while collecting dependencies.
        const template =
          source &&
          typeof source === 'object' &&
          'call' in source &&
          pureTemplate(source)
            ? resolveInput(source, context, depth + 1)
            : source;
        interpolationReads(template, reads, templates, context, depth + 1);
      }
      Object.values(part.args).forEach(visit);
    } else reads.add(null);
  }
  try {
    checkExpressionDepth(depth);
    new ExpressionParser().parse(value).forEach(visit);
  } catch {
    reads.add(null);
  }
}

export function currentAction(
  context: Record<string, unknown>,
  current?: { button: number; mount: number },
) {
  const stamp = context[0];
  if (!(stamp instanceof ActionVersion)) return true;
  for (let i = 0; i < stamp.shifted; i++) context[i] = context[i + 1];
  delete context[stamp.shifted];
  return (
    (!stamp.button ||
      (current?.button === stamp.button &&
        (stamp.mount === undefined || current.mount === stamp.mount))) &&
    stamp.current()
  );
}

// Web Core can coerce an absent argument to a default before an action is
// dispatched. In particular @index is a system function outside any catalog
// invoker. Check the resolved argument in the clicked row before that coercion.
export const actionBinding = createFunctionImplementation(
  {
    name: 'omochiActionBinding',
    returnType: 'any',
    schema: z.object({ value: z.unknown(), caller: z.string().optional() }),
  },
  ({ value, caller }, context) => {
    if (caller !== undefined) {
      assertResolvedInput(value, caller);
      if (caller === 'formatString' && typeof value === 'string') {
        const paths = new Set<string | null>();
        const pending = new Set<string>();
        interpolationReads(value, paths, pending, context);
        for (const path of pending)
          interpolationReads(
            context.dataModel.get(context.resolvePath(path)),
            paths,
            pending,
            context,
          );
        if (
          !draftsFor(context.dataModel).capture(context, [
            ...paths,
            ...pending,
          ])()
        )
          throw new Error('invalid interpolation input');
        for (const path of paths)
          if (path !== null)
            assertResolvedInput(
              context.dataModel.get(context.resolvePath(path)),
              caller,
            );
      }
      if (caller === '@index') {
        // TextField writes numeric edits as strings. Coerce just this
        // argument, leaving other references to the same data untouched.
        const offset =
          typeof value === 'string' &&
          /^[+-]?(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i.test(value.trim())
            ? Number(value)
            : value;
        if (!Number.isFinite(offset))
          throw new Error('@index requires a finite offset');
        return offset;
      }
      return value;
    }
    // Only userMessage consumes a DynamicString. Keep missing summaries
    // absent and preserve typed data in the context, even for the same path.
    if (value == null) return value;
    return typeof value === 'object' ? JSON.stringify(value) : String(value);
  },
);

/** Check the declaration before the binder resolves it, but fail only when
 * this particular action is invoked. The private marker can't occur in JSON. */
export function guardActionInput(
  action: object,
  catalogId: string,
  functions: ReadonlyMap<string, unknown>,
  button = false,
) {
  const { event, functionCall } = action as {
    event?: { context?: Record<string, unknown>; userMessage?: unknown };
    functionCall?: object;
  };
  let changed = false;
  const reads = new Set<string | null>();
  const templates = new Set<string>();
  const interpolated = new Set<string>();
  let calls = false;
  function binding(value: unknown, caller?: string) {
    changed = true;
    return {
      '@call': actionBinding.name,
      catalogId,
      args: caller === undefined ? { value } : { value, caller },
    };
  }
  function guard(value: unknown, caller?: string): unknown {
    if (!value || typeof value !== 'object') return value;
    if (Array.isArray(value)) return value.map((v) => guard(v, caller));
    if ('@path' in value) {
      if (typeof value['@path'] === 'string') reads.add(value['@path']);
      return caller ? binding(value, caller) : value;
    }
    if ('@call' in value && typeof value['@call'] === 'string') {
      const implementation = functions.get(value['@call']);
      calls ||=
        !implementation ||
        implementation !== synchronousBasic.functions.get(value['@call']);
      const name = value['@call'];
      // Validate the entire offset, including nested call results. Omission
      // is the only case in which the system function may default to zero.
      if (name === '@index' && !('catalogId' in value)) {
        changed = true;
        const args =
          'args' in value &&
          value.args &&
          typeof value.args === 'object' &&
          'offset' in value.args
            ? { offset: binding(guard(value.args.offset), name) }
            : {};
        return { '@call': templateIndex.name, catalogId, args };
      }
      if (!('args' in value) || !value.args || typeof value.args !== 'object')
        return value;
      if (name === 'formatString' && 'value' in value.args) {
        const template = value.args.value;
        if (template && typeof template === 'object' && '@call' in template)
          return {
            ...value,
            args: { ...value.args, value: binding(guard(template), name) },
          };
        if (typeof template === 'string') interpolated.add(template);
        else if (
          template &&
          typeof template === 'object' &&
          '@path' in template &&
          typeof template['@path'] === 'string'
        )
          templates.add(template['@path']);
      }
      // The built-in merger checks its operands recursively and reports
      // non-objects itself. Nested calls still guard their own arguments.
      const ownChecks = functions.get(name) === mergeObjectsFunction;
      return {
        ...value,
        args: fields(value.args, ownChecks ? undefined : name),
      };
    }
    return fields(value, caller);
  }
  function fields(value: object, caller?: string) {
    return Object.fromEntries(
      Object.entries(value).map(([key, item]) => [key, guard(item, caller)]),
    );
  }
  if (!event) {
    const guarded = guard(functionCall);
    return changed ? { ...action, functionCall: guarded } : action;
  }
  try {
    assertInputExpressionDepth(event.context?.input);
  } catch {
    return {
      ...action,
      event: { ...event, context: { ...event.context, input: depthError } },
    };
  }
  let context = event.context && fields(event.context);
  const summary = event.userMessage;
  const userMessage =
    summary &&
    typeof summary === 'object' &&
    ('@path' in summary || '@call' in summary)
      ? binding(guard(summary))
      : summary;
  if (calls || button || reads.size || interpolated.size || templates.size) {
    // Integer names are evaluated first. Shift the contiguous prefix one
    // place, preserving both expression order and all caller-supplied names.
    context ??= {};
    let shifted = 0;
    while (Object.hasOwn(context, shifted)) shifted++;
    for (let i = shifted; i > 0; i--) context[i] = context[i - 1];
    context[0] = {
      '@call': actionVersion.name,
      catalogId,
      args: {
        shifted,
        button: button ? ++nextButton : 0,
        mount: 0,
        reads: [...reads],
        templates: [...templates],
        interpolated: [...interpolated],
      },
    };
    changed = true;
  }
  if (!changed) return action;
  return {
    ...action,
    event: {
      ...event,
      ...(context && { context }),
      ...(userMessage !== undefined && { userMessage }),
    },
  };
}

/** Resolve expression syntax once; values obtained from the model are already data. */
export function resolveInput(
  value: unknown,
  context: DataContext,
  depth = 0,
): unknown {
  checkExpressionDepth(depth);
  if (!value || typeof value !== 'object') return value;
  if (Array.isArray(value))
    return value.map((item) => resolveInput(item, context, depth + 1));
  if ('path' in value) {
    if (typeof value.path !== 'string')
      throw new Error('invalid input reference');
    const resolved: unknown = context.resolveDynamicValue({
      '@path': value.path,
    });
    if (resolved === undefined)
      throw new Error(`missing input reference: ${value.path}`);
    return resolved;
  }
  if ('call' in value) {
    if (value.call === 'omochiMergeObjects') {
      const args = (value as { args?: { objects?: unknown } }).args;
      return mergeInputs(args?.objects, context, depth + 1);
    }
    const call = value as {
      call: unknown;
      args?: unknown;
      returnType?: unknown;
    };
    if (
      typeof call.call !== 'string' ||
      !call.args ||
      typeof call.args !== 'object' ||
      Array.isArray(call.args)
    )
      throw new Error('invalid input function');
    const args = Object.fromEntries(
      Object.entries(call.args).map(([key, item]) => [
        key,
        resolveInput(item, context, depth + 1),
      ]),
    );
    // Invoking directly avoids interpreting path/call properties in resolved data a second time.
    const result: unknown = context.functionInvoker(
      call.call,
      args,
      context,
      new AbortController().signal,
    );
    const resolved = isSignal(result) ? peekValue(result) : result;
    if (resolved === undefined) throw new Error('input function failed');
    return resolved;
  }
  return Object.fromEntries(
    Object.entries(value).map(([key, item]) => [
      key,
      resolveInput(item, context, depth + 1),
    ]),
  );
}
function mergeInputs(
  objects: unknown,
  context: DataContext,
  depth = 0,
): Record<string, unknown> {
  if (!Array.isArray(objects))
    throw new Error('mergeObjects expects an objects array');
  const entries = new Map<string, unknown>();
  for (const expression of objects) {
    const object = resolveInput(expression, context, depth + 1);
    if (!object || typeof object !== 'object' || Array.isArray(object))
      throw new Error('mergeObjects expects JSON objects');
    for (const [key, value] of Object.entries(object)) {
      if (entries.has(key)) throw new Error(`duplicate input key: ${key}`);
      entries.set(key, value);
    }
  }
  return Object.fromEntries(entries);
}
export const mergeObjectsFunction = createFunctionImplementation(
  {
    name: 'omochiMergeObjects',
    returnType: 'object',
    schema: z.object({ objects: z.array(z.unknown()) }),
  },
  ({ objects }) => {
    // A2UI 0.15 resolves function arguments recursively before execution.
    // Values containing path/call keys are now model data, never expressions.
    const entries = new Map<string, unknown>();
    for (const object of objects) {
      if (!object || typeof object !== 'object' || Array.isArray(object))
        throw new Error('mergeObjects expects JSON objects');
      assertResolvedInput(object);
      for (const [key, value] of Object.entries(object)) {
        if (entries.has(key)) throw new Error(`duplicate input key: ${key}`);
        entries.set(key, value);
      }
    }
    return Object.fromEntries(entries);
  },
);

export function assertResolvedInput(
  value: unknown,
  functionName?: string,
): void {
  if (value === depthError) throw new Error(depthError.description);
  if (value === undefined) {
    const prefix = functionName
      ? `Validation failed for function '${functionName}': `
      : '';
    throw new Error(prefix + 'action input could not be resolved');
  }
  if (value && typeof value === 'object')
    for (const item of Object.values(value))
      assertResolvedInput(item, functionName);
}

/** A2UI 0.15 DynamicValue excludes null literals; Omochi void actions use null. */
export const nullInputFunction = createFunctionImplementation(
  {
    name: 'omochiNull',
    returnType: 'any',
    schema: z.object({}),
  },
  () => null,
);

// Web Core 0.18 coerces missing bindings to false in its boolean operators.
// Reject missing operands before applying the DynamicBoolean conversion.
const operand = z.unknown().refine((value) => value !== undefined);
const booleanList = z.object({ values: z.array(operand).min(2) }).strict();
function booleanOperators(truth: (value: unknown) => boolean) {
  return [
    createFunctionImplementation(
      { name: 'and', returnType: 'boolean', schema: booleanList },
      ({ values }) => values.every(truth),
    ),
    createFunctionImplementation(
      { name: 'or', returnType: 'boolean', schema: booleanList },
      ({ values }) => values.some(truth),
    ),
    createFunctionImplementation(
      {
        name: 'not',
        returnType: 'boolean',
        schema: z.object({ value: operand }).strict(),
      },
      ({ value }) => !truth(value),
    ),
  ];
}

export const modernBooleans = booleanOperators((value) => {
  if (typeof value === 'string') return value.toLowerCase() === 'true';
  if (value && typeof value === 'object' && 'valid' in value)
    return value.valid === true;
  return typeof value === 'number' || typeof value === 'boolean'
    ? Boolean(value)
    : false;
});

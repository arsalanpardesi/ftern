/**
 * Thin React wrapper for ftern web components (ui_components_spec §9).
 * React is a peer of the host app and is never bundled here.
 *
 * Usage:
 *   import React from "react";
 *   import { createFternReact } from "./ftern-ui-react.js";
 *   const { FternView, FternStatement, FternQueryGrid, FternKpi, FternWaterfall, FternInputGrid } = createFternReact(React);
 */

import type { FternConnection } from "./connections.js";
import type { ComponentBinding, ViewSpec } from "./components.js";
import type { ScaleMode, SignStyle } from "./decimal.js";
import { registerElements } from "./components.js";

export interface ReactLike {
  createElement(type: unknown, props?: Record<string, unknown> | null, ...children: unknown[]): unknown;
  useEffect(effect: () => void | (() => void), deps?: ReadonlyArray<unknown>): void;
  useRef<T>(initialValue: T): { current: T };
}

export interface FternReactProps {
  connection?: FternConnection | null;
  binding?: ComponentBinding | null;
  spec?: ViewSpec | null;
  heading?: string;
  notes?: string;
  scale?: ScaleMode;
  signStyle?: SignStyle;
  drill?: boolean;
  readOnly?: boolean;
  actualsThrough?: string | null;
  className?: string;
  onSelect?: (detail: Record<string, unknown>) => void;
  onDrill?: (detail: Record<string, unknown>) => void;
  onError?: (detail: Record<string, unknown>) => void;
  onCommitted?: (detail: Record<string, unknown>) => void;
}

const EVENT_MAP: ReadonlyArray<[string, keyof FternReactProps]> = [
  ["ftern-select", "onSelect"],
  ["ftern-drill", "onDrill"],
  ["ftern-error", "onError"],
  ["ftern-committed", "onCommitted"],
];

function wrapTag(React: ReactLike, tag: string) {
  return function FternReactComponent(props: FternReactProps) {
    const ref = React.useRef<HTMLElement | null>(null);

    React.useEffect(() => {
      registerElements();
      const el = ref.current as Record<string, unknown> | null;
      if (!el) return;
      if (props.heading !== undefined) el.heading = props.heading;
      if (props.notes !== undefined) el.notes = props.notes;
      if (props.scale !== undefined) el.scale = props.scale;
      if (props.signStyle !== undefined) el.signStyle = props.signStyle;
      if (props.drill !== undefined) el.drill = props.drill;
      if (props.readOnly !== undefined) el.readOnly = props.readOnly;
      if (props.actualsThrough !== undefined) el.actualsThrough = props.actualsThrough;
      if (props.binding !== undefined) el.binding = props.binding;
      if (props.spec !== undefined) el.spec = props.spec;
      if (props.connection !== undefined) el.connection = props.connection;
    }, [
      props.connection,
      props.binding,
      props.spec,
      props.heading,
      props.notes,
      props.scale,
      props.signStyle,
      props.drill,
      props.readOnly,
      props.actualsThrough,
    ]);

    React.useEffect(() => {
      const el = ref.current;
      if (!el) return;
      const cleanups: Array<() => void> = [];
      for (const [evName, propKey] of EVENT_MAP) {
        const handler = props[propKey] as ((detail: Record<string, unknown>) => void) | undefined;
        if (!handler) continue;
        const listener = (ev: Event) => handler((ev as CustomEvent<Record<string, unknown>>).detail);
        el.addEventListener(evName, listener);
        cleanups.push(() => el.removeEventListener(evName, listener));
      }
      return () => {
        for (const fn of cleanups) fn();
      };
    }, [props.onSelect, props.onDrill, props.onError, props.onCommitted]);

    return React.createElement(tag, { ref, class: props.className });
  };
}

export function createFternReact(React: ReactLike) {
  return {
    FternView: wrapTag(React, "ftern-view"),
    FternStatement: wrapTag(React, "ftern-statement"),
    FternQueryGrid: wrapTag(React, "ftern-query-grid"),
    FternKpi: wrapTag(React, "ftern-kpi"),
    FternWaterfall: wrapTag(React, "ftern-waterfall"),
    FternTimeseries: wrapTag(React, "ftern-timeseries"),
    FternScenarioCompare: wrapTag(React, "ftern-scenario-compare"),
    FternLineage: wrapTag(React, "ftern-lineage"),
    FternRun: wrapTag(React, "ftern-run"),
    FternRuns: wrapTag(React, "ftern-runs"),
    FternPeriods: wrapTag(React, "ftern-periods"),
    FternAudit: wrapTag(React, "ftern-audit"),
    FternStamp: wrapTag(React, "ftern-stamp"),
    FternInputGrid: wrapTag(React, "ftern-input-grid"),
    FternDriver: wrapTag(React, "ftern-driver"),
  };
}

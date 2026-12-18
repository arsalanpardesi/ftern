import { registerElements } from "./ftern-ui.js";
const EVENT_MAP = [
    ["ftern-select", "onSelect"],
    ["ftern-drill", "onDrill"],
    ["ftern-error", "onError"],
    ["ftern-committed", "onCommitted"],
];
function wrapTag(React, tag) {
    return function FternReactComponent(props) {
        const ref = React.useRef(null);
        React.useEffect(() => {
            registerElements();
            const el = ref.current;
            if (!el)
                return;
            if (props.heading !== undefined)
                el.heading = props.heading;
            if (props.notes !== undefined)
                el.notes = props.notes;
            if (props.scale !== undefined)
                el.scale = props.scale;
            if (props.signStyle !== undefined)
                el.signStyle = props.signStyle;
            if (props.drill !== undefined)
                el.drill = props.drill;
            if (props.readOnly !== undefined)
                el.readOnly = props.readOnly;
            if (props.actualsThrough !== undefined)
                el.actualsThrough = props.actualsThrough;
            if (props.binding !== undefined)
                el.binding = props.binding;
            if (props.spec !== undefined)
                el.spec = props.spec;
            if (props.connection !== undefined)
                el.connection = props.connection;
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
            if (!el)
                return;
            const cleanups = [];
            for (const [evName, propKey] of EVENT_MAP) {
                const handler = props[propKey];
                if (!handler)
                    continue;
                const listener = (ev) => handler(ev.detail);
                el.addEventListener(evName, listener);
                cleanups.push(() => el.removeEventListener(evName, listener));
            }
            return () => {
                for (const fn of cleanups)
                    fn();
            };
        }, [props.onSelect, props.onDrill, props.onError, props.onCommitted]);
        return React.createElement(tag, { ref, class: props.className });
    };
}
export function createFternReact(React) {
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

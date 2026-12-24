import { registerElements } from "./ftern-ui.js";
const EVENT_MAP = [
    ["ftern-select", "onSelect"],
    ["ftern-drill", "onDrill"],
    ["ftern-error", "onError"],
    ["ftern-committed", "onCommitted"],
    ["ftern-param-change", "onParamChange"],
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
            if (props.allowHold !== undefined)
                el.allowHold = props.allowHold;
            if (props.readOnly !== undefined)
                el.readOnly = props.readOnly;
            if (props.inlineLineage !== undefined)
                el.inlineLineage = props.inlineLineage;
            if (props.viewTitle !== undefined)
                el.viewTitle = props.viewTitle;
            if (props.componentId !== undefined)
                el.componentId = props.componentId;
            if (props.workspaceName !== undefined)
                el.workspaceName = props.workspaceName;
            if (props.actualsThrough !== undefined)
                el.actualsThrough = props.actualsThrough;
            if (props.paramName !== undefined)
                el.paramName = props.paramName;
            if (props.label !== undefined)
                el.label = props.label;
            if (props.options !== undefined)
                el.options = props.options;
            if (props.value !== undefined)
                el.value = props.value;
            if (props.allowNull !== undefined)
                el.allowNull = props.allowNull;
            if (props.binding !== undefined)
                el.binding = props.binding;
            if (props.writeBinding !== undefined)
                el.writeBinding = props.writeBinding;
            if (props.queryBinding !== undefined)
                el.queryBinding = props.queryBinding;
            if (props.spec !== undefined)
                el.spec = props.spec;
            if (props.connection !== undefined)
                el.connection = props.connection;
            if ((props.paramName !== undefined || props.options !== undefined || props.value !== undefined) &&
                typeof el.render === "function") {
                el.render();
            }
        }, [
            props.connection,
            props.binding,
            props.writeBinding,
            props.queryBinding,
            props.spec,
            props.heading,
            props.notes,
            props.scale,
            props.signStyle,
            props.drill,
            props.allowHold,
            props.readOnly,
            props.inlineLineage,
            props.viewTitle,
            props.componentId,
            props.workspaceName,
            props.actualsThrough,
            props.paramName,
            props.label,
            props.options,
            props.value,
            props.allowNull,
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
        }, [props.onSelect, props.onDrill, props.onError, props.onCommitted, props.onParamChange]);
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
        FternVersionPicker: wrapTag(React, "ftern-version-picker"),
        FternPeriodPicker: wrapTag(React, "ftern-period-picker"),
        FternMemberPicker: wrapTag(React, "ftern-member-picker"),
        FternInputGrid: wrapTag(React, "ftern-input-grid"),
        FternDriver: wrapTag(React, "ftern-driver"),
    };
}

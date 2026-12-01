import { DeadzoneControl, LayoutControl, RumbleControl, ThresholdControl, useNoMotors } from "./controls";
import { Row } from "./Row";
import type { GroupProps } from "./types";

/** Controls: the face buttons, the stick dead zone, the trigger press point and vibration. */
export function ControlsGroup({ show }: GroupProps) {
  const noMotors = useNoMotors();
  return (
    <>
      {show("layout") && (
        <Row id="layout">
          <LayoutControl />
        </Row>
      )}
      {show("deadzone") && (
        <Row id="deadzone">
          <DeadzoneControl />
        </Row>
      )}
      {show("trigger") && (
        <Row id="trigger">
          <ThresholdControl />
        </Row>
      )}
      {show("rumble") && (
        <Row id="rumble" help={noMotors ? "This receiver has no motors: there is nothing to vibrate." : undefined}>
          <RumbleControl />
        </Row>
      )}
    </>
  );
}

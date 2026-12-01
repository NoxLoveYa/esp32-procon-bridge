import { Headline } from "./Banners";
import { ControllerCard } from "./ControllerCard";
import { EspCard } from "./EspCard";
import { LiveView } from "./LiveView";
import { SwitchCard } from "./SwitchCard";

/** The first section: the headline of the bridge state, the three devices, and the live controller view. */
export function Overview() {
  return (
    <div className="overview">
      <Headline />
      <div className="strip">
        <ControllerCard />
        <EspCard />
        <SwitchCard />
      </div>
      <LiveView />
    </div>
  );
}

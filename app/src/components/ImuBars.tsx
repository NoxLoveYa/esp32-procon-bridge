import { useLive } from "../store";
import { dps, g3 } from "../ui/format";
import { accelG, gyroDps } from "../ui/pad";

/** Scale of the bars: a full half is this much. A larger value fills the half and the number still shows it. */
const GYRO_FULL_DPS = 360;
const ACCEL_FULL_G = 2;

function Bar({ axis, value, full, text }: { axis: string; value: number; full: number; text: string }) {
  const f = Math.max(-1, Math.min(1, value / full));
  return (
    <div className="imu-row">
      <span className="imu-axis">{axis}</span>
      <div className="imu-track">
        <div className="imu-zero" />
        <div className="imu-fill" data-neg={f < 0} style={{ left: f < 0 ? `${50 + f * 50}%` : "50%", width: `${Math.abs(f) * 50}%` }} />
      </div>
      <span className="imu-val mono">{text}</span>
    </div>
  );
}

/** The newest IMU sample as the Switch gets it: gyro bars in deg/s, the accel vector in G with its length. */
export function ImuBars() {
  const imu = useLive((s) => s.live?.imu ?? null);
  const stalled = useLive((s) => s.live?.stalled ?? false);
  const gyro = (imu?.gyro ?? [0, 0, 0]).map(gyroDps);
  const accel = (imu?.accel ?? [0, 0, 0]).map(accelG);
  const mag = Math.hypot(accel[0], accel[1], accel[2]);
  const axes = ["X", "Y", "Z"];

  return (
    <div className="imu">
      <div className="imu-group">
        <div className="imu-head">
          <b>Gyro</b>
          <span className="dim">deg/s</span>
          {stalled && <span className="pill warn">IMU stalled (gyro 0)</span>}
        </div>
        {axes.map((a, i) => (
          <Bar key={a} axis={a} value={gyro[i]} full={GYRO_FULL_DPS} text={dps(gyro[i])} />
        ))}
      </div>
      <div className="imu-group">
        <div className="imu-head">
          <b>Accel</b>
          <span className="dim">G, |a| {imu ? mag.toFixed(3) : "–"}</span>
        </div>
        {axes.map((a, i) => (
          <Bar key={a} axis={a} value={accel[i]} full={ACCEL_FULL_G} text={g3(accel[i])} />
        ))}
      </div>
    </div>
  );
}

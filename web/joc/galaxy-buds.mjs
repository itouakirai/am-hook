/**
 * Galaxy Buds 头部跟踪：经 Web Serial 的蓝牙 RFCOMM 连接耳机，打开 360 音频传感器，把 GRV 四元数换成声场的
 * yaw / pitch / roll（与 crates/joc-core 的 head_rotation 相同：左转 yaw、抬头 pitch、右耳向下 roll）。
 * 协议移植自 GalaxyBudsClient（GPL-3.0，与本项目的 AGPL-3.0 兼容）的 SpatialSensorManager / SpatialAudioService：
 * 包 = 0xFD、2 字节长度（低 10 位）、消息 id、负载、CRC-16/XMODEM（覆盖 id 与负载）、0xDD。
 */

/** 蓝牙服务：每种型号只请求一个，否则浏览器的选择框里同一副耳机会出现两次 */
export const BUDS_SERVICES = Object.freeze([
  '2e73a4ad-332d-41fc-90e2-16bef06523f2', // Buds2 及更新型号的专用 RFCOMM 服务
  '00001101-0000-1000-8000-00805f9b34fb', // Buds Pro：标准 SPP
]);

const SOM = 0xfd;
const EOM = 0xdd;
const MSG_SET_SPATIAL = 124;
const MSG_SPATIAL_DATA = 194;
const MSG_SPATIAL_CTRL = 195;
const SPATIAL_GRV = 32;
const CTRL_ATTACH = 0;
const CTRL_DETACH = 1;
const CTRL_KEEP_ALIVE = 4;
/** 耳机要定期收到保活，否则停止发送传感器数据 */
const KEEP_ALIVE_MS = 2000;

export function crc16(bytes) {
  let crc = 0;
  for (const byte of bytes) {
    crc ^= byte << 8;
    for (let bit = 0; bit < 8; bit++) {
      crc = crc & 0x8000 ? ((crc << 1) ^ 0x1021) & 0xffff : (crc << 1) & 0xffff;
    }
  }
  return crc;
}

export function makePacket(id, payload = []) {
  const size = 1 + payload.length + 2;
  const body = [id, ...payload];
  const crc = crc16(body);
  return new Uint8Array([SOM, size & 0xff, (size >> 8) & 3, ...body, crc & 0xff, crc >> 8, EOM]);
}

/** 四元数按 [x, y, z, w] 排列 */
function multiply(a, b) {
  return [
    a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
    a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
    a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
    a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
  ];
}

/** 单位四元数的逆（共轭） */
function conjugate(q) { return [-q[0], -q[1], -q[2], q[3]]; }

/**
 * 朝向里绕重力轴（传感器世界系 Y）的部分：q = H·S，S 绕水平轴，H = 归一化的 [0, y, 0, w]。
 * 耳机倒过来（绕水平轴转 180°）时没有定义，取单位
 */
function heading(q) {
  const norm = Math.hypot(q[1], q[3]);
  return norm > 1e-6 ? [0, q[1] / norm, 0, q[3] / norm] : [0, 0, 0, 1];
}

/**
 * 相对朝向 → 声场角度。传感器坐标 Y 朝上，按 Y（转头）、X（点头）、Z（侧倾）的顺序分解，
 * 对应 ADM 的 Z、X、Y，即 head_rotation 的 yaw → pitch → roll；符号按参考查看器与真机核对过。
 */
export function orientation(q) {
  const [x, y, z, w] = q;
  const m13 = 2 * (x * z + y * w);
  const m33 = 1 - 2 * (x * x + y * y);
  const m23 = 2 * (y * z - x * w);
  const m21 = 2 * (x * y + z * w);
  const m22 = 1 - 2 * (x * x + z * z);
  const m11 = 1 - 2 * (y * y + z * z);
  const m31 = 2 * (x * z - y * w);
  const gimbal = Math.abs(m23) >= 0.9999;
  const pitch = Math.asin(Math.max(-1, Math.min(1, m23)));
  const roll = gimbal ? 0 : Math.atan2(m21, m22);
  const yaw = -(gimbal ? Math.atan2(-m31, m11) : Math.atan2(m13, m33));
  // `|| 0` 把 -0 规范成 0
  return { yaw: yaw || 0, pitch: pitch || 0, roll: roll || 0 };
}

/** 串口、协议流与朝向参考 */
export class GalaxyBudsTracker {
  constructor({ onPose = () => {}, onStatus = () => {} } = {}) {
    this.onPose = onPose;
    this.onStatus = onStatus;
    this.port = null;
    this.writer = null;
    this.reader = null;
    this.keepAlive = null;
    this.stopping = false;
    this.reset();
  }

  reset() {
    this.rx = [];
    /** 最新样本；参考样本（连接后第一个或回正时的）与它的水平朝向 */
    this.last = null;
    this.reference = null;
    this.heading = null;
  }

  /** 要在点击事件里直接调用：requestPort 需要用户激活，之前不能有 await */
  async connect(service = BUDS_SERVICES[0]) {
    if (this.port) return;
    if (!navigator.serial) throw new Error('Web Serial is unavailable in this browser');
    if (!BUDS_SERVICES.includes(service)) throw new Error('Unknown Galaxy Buds service');
    const port = await navigator.serial.requestPort({
      allowedBluetoothServiceClassIds: [service],
      filters: [{ bluetoothServiceClassId: service }],
    });
    this.port = port;
    try {
      // RFCOMM 不用波特率，但 open() 要求给一个
      await port.open({ baudRate: 9600 });
      this.writer = port.writable.getWriter();
      this.stopping = false;
      this.reset();
      await this.send(MSG_SET_SPATIAL, [1]);
      await this.send(MSG_SPATIAL_CTRL, [CTRL_ATTACH]);
      this.keepAlive = setInterval(() => { this.send(MSG_SPATIAL_CTRL, [CTRL_KEEP_ALIVE]).catch(() => {}); }, KEEP_ALIVE_MS);
      this.onStatus('connected');
      this.readLoop(port);
    } catch (error) {
      await this.cleanup(port);
      throw error;
    }
  }

  async send(id, payload) {
    if (!this.writer) throw new Error('Galaxy Buds are disconnected');
    await this.writer.write(makePacket(id, payload));
  }

  async readLoop(port) {
    try {
      this.reader = port.readable.getReader();
      while (!this.stopping) {
        const { value, done } = await this.reader.read();
        if (done) break;
        this.feed(value);
      }
    } catch (error) {
      if (!this.stopping) this.onStatus(`error: ${error.message || error}`);
    } finally {
      // 耳机断开或读出错：自己收尾（主动断开时 disconnect 负责）
      if (!this.stopping && this.port === port) {
        await this.cleanup(port);
        this.onStatus('disconnected');
      }
    }
  }

  /**
   * 收到的字节（可能是半个包或好几个包）。0xFD 也会出现在数据里（例如从包中间开始收）：包尾或 CRC 不对时只跳过这一个
   * 字节往后找，不按它的长度整段丢掉（会连带丢掉后面完好的包）
   */
  feed(chunk) {
    const rx = this.rx;
    for (const byte of chunk) rx.push(byte);
    let at = rx.indexOf(SOM);
    while (at >= 0) {
      let total = this.frameAt(at);
      if (total === 0) {
        // 还没收全。长度可能是乱的（最长要等 1 KB）：后面已经有完整的有效包，就从那里接着解析
        let next = rx.indexOf(SOM, at + 1);
        while (next >= 0 && this.frameAt(next) <= 0) next = rx.indexOf(SOM, next + 1);
        if (next < 0) break;
        at = next;
        total = this.frameAt(at);
      }
      if (total < 0) { at = rx.indexOf(SOM, at + 1); continue; }
      const body = rx.slice(at + 3, at + total - 3);
      at = rx.indexOf(SOM, at + total);
      this.message(body);
    }
    rx.splice(0, at < 0 ? rx.length : at);
  }

  /** rx[at] 起的包：完整有效时返回总长，还没收全返回 0，不是有效的包返回 -1 */
  frameAt(at) {
    const rx = this.rx;
    if (rx.length < at + 3) return 0;
    const size = ((rx[at + 2] << 8) | rx[at + 1]) & 0x3ff;
    // 至少要有 id 与 2 字节 CRC
    if (size < 3) return -1;
    const total = 3 + size + 1;
    if (rx.length < at + total) return 0;
    if (rx[at + total - 1] !== EOM) return -1;
    const crc = rx[at + total - 3] | (rx[at + total - 2] << 8);
    return crc16(rx.slice(at + 3, at + total - 3)) === crc ? total : -1;
  }

  /** 一个完整的消息（id + 负载）；只关心 GRV（游戏旋转向量：重力定准的朝向，水平方向起点任意） */
  message(body) {
    if (body[0] !== MSG_SPATIAL_DATA || body[1] !== SPATIAL_GRV || body.length < 10) return;
    const int16 = (at) => ((body[at] | (body[at + 1] << 8)) << 16) >> 16;
    const q = [int16(2), int16(4), int16(6), int16(8)].map((value) => value / 10000);
    const norm = Math.hypot(...q);
    if (!Number.isFinite(norm) || norm < 0.5 || norm > 1.5) return;
    this.last = q.map((value) => value / norm);
    if (!this.reference) this.setReference(this.last);
    this.onPose(orientation(this.relative(this.last)));
  }

  /**
   * 头部朝向：相对参考样本的世界系旋转 D = q·q_r⁻¹（与参考实现相同，和耳机在耳朵里的角度无关），
   * 再换到参考时面朝的方向上：H⁻¹·D·H，H 是参考样本绕重力轴的朝向。
   * GRV 的水平起点是任意的，直接按世界轴分解 D 时，人相对它转了 180° 点头与侧倾就反了、转 90° 两者互换；
   * 换到 H 之后与 GRV 起点、连接时面朝哪里都无关，回正也会按当时的朝向重新定轴（例如连上之后才戴上耳机）。
   * H 是耳机的朝向，与脸的朝向还差耳机在耳朵里的固定偏角（未知，按 0 处理）；
   * H 为单位时（GRV 起点正好与耳机朝向一致）与参考实现的 D 相同。
   */
  relative(q) {
    const delta = multiply(q, conjugate(this.reference));
    return multiply(conjugate(this.heading), multiply(delta, this.heading));
  }

  setReference(q) {
    this.reference = q;
    this.heading = heading(q);
  }

  /** 把现在的朝向当作正前方 */
  recenter() {
    if (this.last) this.setReference(this.last);
    this.onPose({ yaw: 0, pitch: 0, roll: 0 });
  }

  async disconnect() {
    if (!this.port) return;
    this.stopping = true;
    const port = this.port;
    try {
      if (this.writer) {
        await this.send(MSG_SPATIAL_CTRL, [CTRL_DETACH]);
        await this.send(MSG_SET_SPATIAL, [0]);
      }
    } catch { /* 耳机可能已经断开 */ }
    if (this.reader) {
      try { await this.reader.cancel(); } catch { /* 已经关闭 */ }
    }
    await this.cleanup(port);
    this.onStatus('disconnected');
  }

  async cleanup(port = this.port) {
    clearInterval(this.keepAlive);
    this.keepAlive = null;
    if (this.reader) {
      try { this.reader.releaseLock(); } catch { /* 读循环可能还没退出 */ }
      this.reader = null;
    }
    if (this.writer) {
      try { this.writer.releaseLock(); } catch { /* 串口可能已经关闭 */ }
      this.writer = null;
    }
    if (port) {
      try { await port.close(); } catch { /* 已经关闭 */ }
    }
    if (this.port === port) this.port = null;
  }
}

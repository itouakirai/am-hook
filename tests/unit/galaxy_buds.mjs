// Galaxy Buds 头部跟踪（web/joc/galaxy-buds.mjs）：协议成帧、断包与坏包、朝向换算与回正、设备选择框的请求
import assert from 'node:assert/strict';
import test from 'node:test';
import { BUDS_SERVICES, GalaxyBudsTracker, crc16, makePacket } from '../../web/joc/galaxy-buds.mjs';

/** 传感器坐标里绕 axis 转 angle 的四元数 [x, y, z, w] */
const axisAngle = (axis, angle) => [...axis.map((v) => v * Math.sin(angle / 2)), Math.cos(angle / 2)];
const multiply = (a, b) => [
  a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
  a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
  a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
  a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
];
const TURN = [0, 1, 0];
const NOD = [1, 0, 0];
const TILT = [0, 0, 1];
const DEG = Math.PI / 180;
/** 耳机发来的 GRV 包：x y z w 各 int16（× 10000），最后一个字节是标志 */
const grv = (q) => {
  const bytes = [32];
  for (const value of q) {
    const n = Math.round(value * 10000);
    bytes.push(n & 0xff, (n >> 8) & 0xff);
  }
  return makePacket(194, [...bytes, 0]);
};
const collect = () => {
  const poses = [];
  const tracker = new GalaxyBudsTracker({ onPose: (pose) => poses.push(pose) });
  return { tracker, poses, send: (q) => { tracker.feed(grv(q)); return poses.at(-1); } };
};
const near = (actual, expected, label) => assert.ok(Math.abs(actual - expected) < 0.005, `${label}: ${actual} != ${expected}`);

test('Galaxy Buds protocol framing uses CRC-16/XMODEM and expected service UUIDs', () => {
  assert.equal(crc16(Buffer.from('123456789')), 0x31c3);
  assert.deepEqual(BUDS_SERVICES, ['2e73a4ad-332d-41fc-90e2-16bef06523f2', '00001101-0000-1000-8000-00805f9b34fb']);
  const packet = makePacket(124, [1]);
  assert.deepEqual([...packet], [0xfd, 4, 0, 124, 1, 0x15, 0x5d, 0xdd]);
});

test('tracker accepts fragmented quaternion packets, recenters and ignores corrupt CRCs', () => {
  const poses = [];
  const tracker = new GalaxyBudsTracker({ onPose: (pose) => poses.push(pose) });
  const payload = [32, 0, 0, 0, 0, 0, 0, 0x10, 0x27];
  const packet = makePacket(194, payload);
  tracker.feed(packet.slice(0, 4));
  assert.equal(poses.length, 0);
  tracker.feed(packet.slice(4));
  assert.equal(poses.length, 1);
  assert.deepEqual(poses[0], { yaw: 0, pitch: 0, roll: 0 });

  const corrupt = makePacket(194, payload);
  corrupt[corrupt.length - 2] ^= 0xff;
  tracker.feed(corrupt);
  assert.equal(poses.length, 1);
  tracker.recenter();
  assert.deepEqual(poses.at(-1), { yaw: 0, pitch: 0, roll: 0 });
});

test('a stray 0xFD only costs one byte: the packet right behind it still arrives', () => {
  const { tracker, poses } = collect();
  // 从包中间开始收：0xFD 后面的「长度」指向下一个真包里面
  tracker.feed([0x12, 0xfd, 0x05, 0x00, ...grv([0, 0, 0, 1])]);
  assert.equal(poses.length, 1);
  tracker.feed([0xfd, 0xfd, ...grv(axisAngle(TURN, 30 * DEG))]);
  assert.equal(poses.length, 2);
  near(Math.abs(poses[1].yaw), 30 * DEG, 'yaw');
});

test('Buds yaw mapping uses the corrected scene direction', () => {
  const poses = [];
  const tracker = new GalaxyBudsTracker({ onPose: (pose) => poses.push(pose) });
  const packetFor = (y, w) => makePacket(194, [32, 0, 0, y & 0xff, (y >> 8) & 0xff, 0, 0, w & 0xff, (w >> 8) & 0xff]);
  tracker.feed(packetFor(0, 10000));
  tracker.feed(packetFor(2474, 9689));
  assert.ok(poses[1].yaw < 0, `expected corrected yaw sign, got ${poses[1].yaw}`);
});

test('turning, nodding and tilting each move only their own angle', () => {
  const { send } = collect();
  send([0, 0, 0, 1]);
  const turn = send(axisAngle(TURN, 40 * DEG));
  near(Math.abs(turn.yaw), 40 * DEG, 'turn yaw');
  near(turn.pitch, 0, 'turn pitch');
  near(turn.roll, 0, 'turn roll');
  const nod = send(axisAngle(NOD, 20 * DEG));
  near(nod.yaw, 0, 'nod yaw');
  near(Math.abs(nod.pitch), 20 * DEG, 'nod pitch');
  near(nod.roll, 0, 'nod roll');
  const tilt = send(axisAngle(TILT, 15 * DEG));
  near(tilt.yaw, 0, 'tilt yaw');
  near(tilt.pitch, 0, 'tilt pitch');
  near(Math.abs(tilt.roll), 15 * DEG, 'tilt roll');
});

test('after turning 90° and recentering, a nod is still pitch, not roll', () => {
  const { tracker, send } = collect();
  send([0, 0, 0, 1]);
  const nod = axisAngle(NOD, 20 * DEG);
  const before = send(nod);
  const body = axisAngle(TURN, 90 * DEG);
  send(body);
  tracker.recenter();
  const after = send(multiply(body, nod));
  near(after.yaw, 0, 'yaw');
  near(after.roll, 0, 'roll');
  near(after.pitch, before.pitch, 'pitch');
});

test('recentering anywhere reads the same head movement the same way as right after connecting', () => {
  // 连接时的样本（世界系零点）不是单位四元数、回正时又转了身：同样的动作，三个角度都和刚连上时一样
  const { tracker, send } = collect();
  const start = multiply(axisAngle(TURN, 25 * DEG), axisAngle(TILT, 10 * DEG));
  const move = multiply(axisAngle(TURN, 30 * DEG), axisAngle(NOD, -15 * DEG));
  send(start);
  const before = send(multiply(start, move));
  const body = multiply(start, multiply(axisAngle(TURN, 120 * DEG), axisAngle(NOD, 5 * DEG)));
  send(body);
  tracker.recenter();
  const after = send(multiply(body, move));
  for (const key of ['yaw', 'pitch', 'roll']) near(after[key], before[key], key);
});

test('each tracker type requests exactly one Bluetooth service to avoid duplicate devices', async () => {
  const original = Object.getOwnPropertyDescriptor(navigator, 'serial');
  let options;
  Object.defineProperty(navigator, 'serial', { configurable: true, value: {
    requestPort: async (request) => { options = request; throw new DOMException('Cancelled', 'NotFoundError'); },
  } });
  try {
    for (const service of BUDS_SERVICES) {
      const tracker = new GalaxyBudsTracker();
      await assert.rejects(tracker.connect(service), { name: 'NotFoundError' });
      assert.deepEqual(options, {
        allowedBluetoothServiceClassIds: [service],
        filters: [{ bluetoothServiceClassId: service }],
      });
    }
  } finally {
    if (original) Object.defineProperty(navigator, 'serial', original);
    else delete navigator.serial;
  }
});

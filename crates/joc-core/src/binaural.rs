//! 耳机空间音频渲染器的公共交互控制、场景导出与坐标辅助（供 Dolby Rosella 与 Apple 空间音频共用）。

const SOURCE_COUNT: usize = 16;
const OBJECTS: usize = SOURCE_COUNT - 1;
const DISTANCE_M: [f64; 3] = [1.00000465, 2.19327927, 6.40177584];
const IDENTITY: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

#[derive(Clone, Copy, Default, PartialEq)]
pub struct Complex {
    pub re: f64,
    pub im: f64,
}

/// 房间尺寸常量（用于限制听者走动范围，与原 18×18×14 m 房间边界一致）。
#[derive(Clone, Copy)]
pub struct RoomConstants {
    pub dims: [f64; 3],
    pub listener: [f64; 3],
}

impl Default for RoomConstants {
    fn default() -> Self {
        Self {
            dims: [18.0, 18.0, 14.0],
            listener: [9.0, 9.0, 7.0],
        }
    }
}

/// 供 3D 声场可视化使用的最新对象位置（ADM 坐标，高度缩放前）与 16 路 RMS 电平。
#[derive(Clone, Copy)]
pub struct Scene {
    pub positions: [[f64; 3]; OBJECTS],
    pub levels: [f64; SOURCE_COUNT],
}

/// 交互控制参数（头部朝向、站位偏移、16 路独奏/静音增益、聚焦与高度倍率）。
#[derive(Clone, Copy, PartialEq)]
pub struct Controls {
    /// 世界坐标 -> 头部坐标的旋转矩阵（由 [`head_rotation`] 生成）
    pub head: [[f64; 3]; 3],
    /// 听者相对聆听位的偏移（米）
    pub walk: [f64; 3],
    /// LFE（0）与 15 个对象（1..=15）的线性增益
    pub gains: [f64; SOURCE_COUNT],
    /// 聚焦强度（0 = 关闭；1 = 面向方向 +6 dB，其余最多 -15 dB）
    pub focus: f64,
    /// 对象高度倍率（1 = 原始混音）
    pub height: f64,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            head: IDENTITY,
            walk: [0.0; 3],
            gains: [1.0; SOURCE_COUNT],
            focus: 0.0,
            height: 1.0,
        }
    }
}

/// 世界坐标 -> 头部坐标旋转矩阵（ADM 坐标轴：+X 右、+Y 前、+Z 上）：
/// 依次左转 `yaw`、抬头 `pitch`、右耳下倾 `roll`（弧度）。全零返回单位矩阵。
pub fn head_rotation(yaw: f64, pitch: f64, roll: f64) -> [[f64; 3]; 3] {
    if yaw == 0.0 && pitch == 0.0 && roll == 0.0 {
        return IDENTITY;
    }
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    let (sr, cr) = roll.sin_cos();
    let turn = [[cy, -sy, 0.0], [sy, cy, 0.0], [0.0, 0.0, 1.0]];
    let nod = [[1.0, 0.0, 0.0], [0.0, cp, -sp], [0.0, sp, cp]];
    let tilt = [[cr, 0.0, sr], [0.0, 1.0, 0.0], [-sr, 0.0, cr]];
    let product = |a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]| {
        let mut out = [[0.0f64; 3]; 3];
        for row in 0..3 {
            for column in 0..3 {
                out[row][column] = (0..3).map(|k| a[row][k] * b[k][column]).sum();
            }
        }
        out
    };
    let orientation = product(&product(&turn, &nod), &tilt);
    let mut inverse = [[0.0f64; 3]; 3];
    for row in 0..3 {
        for column in 0..3 {
            inverse[row][column] = orientation[column][row];
        }
    }
    inverse
}

/// 按距离档位（0 Near / 1 Mid / 2 Far）将 ADM 归一化位置换算为相对听者的米制偏移。
pub fn source_offset(position: &[f64; 3], profile: u32) -> [f64; 3] {
    let scale = DISTANCE_M[(profile as usize).min(2)];
    [position[0] * scale, position[1] * scale, position[2] * scale]
}

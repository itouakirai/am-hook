/*
 * 播放队列核心（与 music.apple.com 的 MusicKit v3 Queue / Shuffler / SerialPlaybackController 逻辑一致）。
 *
 *   - 每个入队条目都会浅拷贝并分配递增的唯一 _qid 与 isAuto 标记：
 *     同一首歌通过「插播」「最后播放」多次入队时互不冲突（选中、移动、移除、取消随机均按对象引用区分）。
 *   - appendTargetIndex：找到当前曲目之后第一个自动续播（isAuto）曲目的位置；
 *     「最后播放」插在所有用户曲目之后、自动续播曲目之前（电台续播等）。
 *   - prepend（插播）：插在 pos + 1（重复插播为 LIFO；整张专辑 / 歌单保持内部顺序）；
 *     随机开启时同步插到 ordered 中当前曲目之后，关闭随机后也不会掉进历史记录。
 *   - append（最后播放）：插在 appendTargetIndex（FIFO）；
 *     随机开启时同步插到 ordered 中用户曲目末尾、自动续播之前。
 *   - 浏览器中挂在 window.AmQueue，Node 单元测试直接 require。
 */
(function (global) {
  'use strict';

  let nextQid = 0;

  function wrapEntry(entry, isAuto = false) {
    return { ...entry, _qid: ++nextQid, isAuto: Boolean(isAuto) };
  }

  /** 就地 Fisher-Yates 打乱 list[start..] */
  function shuffleRange(list, start, rng = Math.random) {
    for (let i = list.length - 1; i > start; i--) {
      const j = start + Math.floor(rng() * (i - start + 1));
      [list[i], list[j]] = [list[j], list[i]];
    }
  }

  function sameOrder(a, b) {
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
    return true;
  }

  /** 随机打乱一份新数组；长度 > 1 时尽量避免与原顺序相同（同 MusicKit _c.shuffleQueue） */
  function shuffledCopy(list, rng = Math.random) {
    if (list.length <= 1) return list.slice();
    const out = list.slice();
    for (let tries = 0; tries < 8; tries++) {
      shuffleRange(out, 0, rng);
      if (!sameOrder(out, list)) break;
    }
    return out;
  }

  class PlaybackQueue {
    constructor(entries = [], options = {}) {
      this.entries = entries.map((entry) => wrapEntry(entry, false));
      this.pos = typeof options.pos === 'number' ? options.pos : (this.entries.length ? 0 : -1);
      if (this.pos >= this.entries.length) this.pos = this.entries.length - 1;
      this.ordered = null;
      this.more = options.more || null;
      this.extending = false;
      const rng = options.rng || Math.random;
      if (options.shuffle) this.setShuffle(true, rng);
      else if (options.ordered) this.ordered = this.entries.slice();
    }

    get length() { return this.entries.length; }
    get isEmpty() { return this.entries.length === 0; }
    get currentItem() { return this.pos >= 0 && this.pos < this.entries.length ? this.entries[this.pos] : null; }

    /** 「最后播放」的插入点：当前曲目之后第一个 isAuto 条目之前，否则队尾（同 MusicKit gc.appendTargetIndex） */
    get appendTargetIndex() {
      const idx = this.entries.findIndex((entry) => entry.isAuto);
      return idx !== -1 && this.pos < idx ? idx : this.entries.length;
    }

    /** 在 entries 上执行 splice；随机开启时同步维护 ordered */
    splice(start, deleteCount = 0, added = [], { syncOrdered = true, orderedIndex = null } = {}) {
      const at = Math.max(0, Math.min(start, this.entries.length));
      const removed = this.entries.splice(at, deleteCount, ...added);
      if (syncOrdered && this.ordered) {
        let insertAt = orderedIndex !== null ? orderedIndex : at;
        if (removed.length) {
          const gone = new Set(removed);
          let shift = 0;
          const next = [];
          for (let i = 0; i < this.ordered.length; i++) {
            const item = this.ordered[i];
            if (gone.has(item)) {
              if (i < insertAt) shift++;
            } else {
              next.push(item);
            }
          }
          this.ordered = next;
          insertAt -= shift;
        }
        if (added.length) {
          const clamped = Math.max(0, Math.min(insertAt, this.ordered.length));
          this.ordered.splice(clamped, 0, ...added);
        }
      }
      return removed;
    }

    /** 插播（MusicKit SerialPlaybackController.prependToQueue）：插在 pos + 1 */
    prepend(items, { clear = false } = {}) {
      const added = (Array.isArray(items) ? items : [items]).filter(Boolean).map((entry) => wrapEntry(entry, false));
      if (!added.length) return [];
      if (clear) this.clearAfterCurrent();
      const start = Math.max(0, this.pos + 1);
      let orderedIndex = null;
      if (this.ordered) {
        const cur = this.currentItem;
        const curAt = cur ? this.ordered.indexOf(cur) : -1;
        orderedIndex = curAt >= 0 ? curAt + 1 : start;
      }
      this.splice(start, 0, added, { orderedIndex });
      return added;
    }

    /** 最后播放（MusicKit SerialPlaybackController.appendToQueue）：插在 appendTargetIndex */
    append(items) {
      const added = (Array.isArray(items) ? items : [items]).filter(Boolean).map((entry) => wrapEntry(entry, false));
      if (!added.length) return [];
      const start = this.appendTargetIndex;
      let orderedIndex = null;
      if (this.ordered) {
        const cur = this.currentItem;
        const curAt = cur ? this.ordered.indexOf(cur) : -1;
        const autoAt = this.ordered.findIndex((entry, i) => entry.isAuto && i > curAt);
        orderedIndex = autoAt !== -1 ? autoAt : this.ordered.length;
      }
      this.splice(start, 0, added, { orderedIndex });
      return added;
    }

    /** 指定位置插入（MusicKit SerialPlaybackController.insertInQueue）：限定在当前曲目之后 */
    insertAt(index, items) {
      const added = (Array.isArray(items) ? items : [items]).filter(Boolean).map((entry) => wrapEntry(entry, false));
      if (!added.length) return [];
      const at = Math.max(this.pos + 1, Math.min(index, this.entries.length));
      let orderedIndex = null;
      if (this.ordered) {
        const ref = this.entries[at];
        const refAt = ref ? this.ordered.indexOf(ref) : -1;
        if (refAt >= 0) {
          orderedIndex = refAt;
        } else {
          const cur = this.currentItem;
          const curAt = cur ? this.ordered.indexOf(cur) : -1;
          const autoAt = this.ordered.findIndex((entry, i) => entry.isAuto && i > curAt);
          orderedIndex = autoAt !== -1 ? autoAt : this.ordered.length;
        }
      }
      this.splice(at, 0, added, { orderedIndex });
      return added;
    }

    /** 自动续播（电台下一批等）：标记为 isAuto 并接在队尾 */
    appendAuto(items) {
      const added = (Array.isArray(items) ? items : [items]).filter(Boolean).map((entry) => wrapEntry(entry, true));
      if (!added.length) return [];
      this.entries.push(...added);
      if (this.ordered) this.ordered.push(...added);
      return added;
    }

    /** 移除 index 处的曲目（不允许移除当前正在播放的曲目） */
    removeAt(index) {
      if (!Number.isInteger(index) || index < 0 || index >= this.entries.length || index === this.pos) return null;
      const [removed] = this.splice(index, 1);
      if (index < this.pos) this.pos--;
      return removed;
    }

    /** 把当前曲目之后的 from 处条目移动到 to（不改动 ordered） */
    move(from, to) {
      if (!Number.isInteger(from) || !Number.isInteger(to)) return false;
      if (from <= this.pos || to <= this.pos || from >= this.entries.length || to >= this.entries.length || from === to) return false;
      const [entry] = this.entries.splice(from, 1);
      this.entries.splice(to, 0, entry);
      return true;
    }

    /** 清除待播曲目（同 MusicKit gc.clearAfterCurrent），同时停掉电台自动续播 */
    clearAfterCurrent() {
      if (this.pos === -1) this.splice(0, this.entries.length);
      else if (this.pos + 1 < this.entries.length) this.splice(this.pos + 1, this.entries.length - (this.pos + 1));
      this.more = null;
    }

    /** 开关随机播放（同 MusicKit _c.shuffleQueue / _c.unshuffleQueue） */
    setShuffle(on, rng = Math.random) {
      if (on && !this.ordered) {
        this.ordered = this.entries.slice();
        const userItems = this.entries.filter((entry) => !entry.isAuto);
        const autoItems = this.entries.filter((entry) => entry.isAuto);
        if (userItems.length <= 1) return;
        const cur = this.currentItem;
        const curInUser = cur && !cur.isAuto ? userItems.indexOf(cur) : -1;
        const head = curInUser >= 0 ? userItems.splice(curInUser, 1) : [];
        this.entries = [...head, ...shuffledCopy(userItems, rng), ...autoItems];
        this.pos = cur ? this.entries.indexOf(cur) : -1;
      } else if (!on && this.ordered) {
        const cur = this.currentItem;
        const rank = new Map(this.ordered.map((entry, i) => [entry, i]));
        const tracked = [];
        const extra = [];
        const autoItems = [];
        for (const entry of this.entries) {
          if (entry.isAuto) autoItems.push(entry);
          else if (rank.has(entry)) tracked.push(entry);
          else extra.push(entry);
        }
        tracked.sort((a, b) => rank.get(a) - rank.get(b));
        this.entries = [...tracked, ...extra, ...autoItems];
        this.pos = cur ? this.entries.indexOf(cur) : -1;
        this.ordered = null;
      }
    }

    /** 当前曲目之后的待播条目及各自在 entries 中的下标 */
    upcoming() {
      const list = [];
      for (let i = Math.max(0, this.pos + 1); i < this.entries.length; i++) list.push({ entry: this.entries[i], index: i });
      return list;
    }

    /** 当前曲目之前的历史条目（最近播放的在前）及各自在 entries 中的下标 */
    history() {
      const list = [];
      for (let i = this.pos - 1; i >= 0; i--) list.push({ entry: this.entries[i], index: i });
      return list;
    }

    /** 播完当前曲目后的下一首条目（与 player.next(true) 一致）；单曲重复或没有时为 null */
    upcomingEntry(repeat) {
      if (repeat === 'one') return null;
      return this.entries[this.pos + 1] || (repeat === 'all' && this.entries.length > 1 ? this.entries[0] : null);
    }
  }

  const api = { PlaybackQueue, wrapEntry, shuffleRange };
  if (typeof module !== 'undefined' && module.exports) module.exports = api;
  else global.AmQueue = api;
})(typeof window !== 'undefined' ? window : globalThis);

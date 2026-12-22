// The paced reading of the study's movement step: the texts, and when each word is due. Only pure
// functions live here, so `node --test hub/web/reading.test.mjs` can check them.

/** One text per attempt, in turn. `↻` marks a slow head turn. The first is READ_VI in hub/src/study.rs. */
export const PASSAGES = [
  {
    name: "Bốn mùa",
    text: "Hà Nội có bốn mùa rõ rệt. Mùa xuân thường có mưa phùn nhẹ và độ ẩm cao. ↻ Mùa hè trời nắng và nóng, đôi khi có mưa rào vào buổi chiều. Mùa thu trời trong và có gió nhẹ. ↻ Mùa đông lạnh và khô, ban đêm nhiệt độ xuống thấp. Vào mùa này, nhiều người mặc áo ấm khi ra đường. ↻",
  },
  {
    name: "Thư viện",
    text: "Thư viện thành phố mở cửa từ bảy giờ sáng đến năm giờ chiều. ↻ Phòng đọc nằm ở tầng hai, còn phòng máy tính nằm ở tầng ba. Mỗi người được mượn năm cuốn sách trong hai tuần. ↻ Khi trả sách, bạn hãy đặt sách lên bàn ở cạnh cửa ra vào. Nhân viên sẽ kiểm tra rồi xếp sách lên giá. ↻",
  },
  {
    name: "Xe buýt",
    text: "Xe buýt số ba mươi hai chạy từ bến xe đến trường đại học. ↻ Mỗi chuyến cách nhau khoảng mười phút, và đi hết tuyến trong một giờ. Hành khách lên xe bằng cửa trước và xuống xe bằng cửa sau. ↻ Vé tháng được bán tại các điểm dừng lớn. Buổi tối, chuyến cuối cùng rời bến lúc chín giờ. ↻",
  },
  {
    name: "Cây lúa",
    text: "Cây lúa được trồng nhiều ở vùng đồng bằng, nơi có đủ nước và đất tốt. ↻ Hạt giống được ngâm nước một ngày trước khi gieo xuống ruộng. Sau khoảng ba tháng, lúa chín và chuyển sang màu vàng. ↻ Người ta gặt lúa, phơi khô rồi cất vào kho. Rơm khô được dùng để trồng nấm hoặc phủ lên luống rau. ↻",
  },
  {
    name: "Pha trà",
    text: "Để pha trà, trước hết bạn đun nước sôi và tráng ấm bằng nước nóng. ↻ Cho một ít trà khô vào ấm, rồi rót nước vào từ từ. Đậy nắp ấm lại và chờ khoảng ba phút. ↻ Sau đó rót trà ra các chén nhỏ, mỗi chén một lượng vừa đủ. Trà còn lại trong ấm có thể pha thêm một lần nữa. ↻",
  },
  {
    name: "Sông Hồng",
    text: "Sông Hồng chảy qua nhiều tỉnh ở miền Bắc rồi đổ ra biển. ↻ Nước sông có màu đỏ nhạt vì mang theo nhiều phù sa. Vào mùa mưa, mực nước dâng cao và dòng chảy mạnh hơn. ↻ Vào mùa khô, nước rút và để lộ những bãi cát dài. Người dân ven sông trồng ngô và rau trên đất bãi. ↻",
  },
];

export const LEAD_S = 1;
export const TAIL_S = 0.5;
export const COMMA_S = 0.25;
export const STOP_S = 0.45;
export const TURN_S = 2.5;
/** A step too short for this much per word shrinks everything by the same share. */
const MIN_WORD_S = 0.1;
/** A correction larger than this is followed at once, a smaller one never moves the text back. */
const SNAP_S = 1.5;
/** Without a new message the position runs at most this far past the last one. */
const COAST_S = 2;

/** Words and turn marks in order. In written Vietnamese a space-separated word is one syllable. */
export const tokens = (text) => String(text ?? "").match(/↻|[^\s↻]+/g) ?? [];

const pauseAfter = (word) =>
  /[.!?…]["”')]*$/.test(word) ? STOP_S : /[,;:]["”')]*$/.test(word) ? COMMA_S : 0;

function layout(text, seconds) {
  const all = tokens(text);
  const none = { items: [], words: 0, word: 0 };
  none.words = all.filter((t) => t !== "↻").length;
  if (!all.length || !(seconds > 0)) return none;
  const fixed = all.reduce((a, t) => a + (t === "↻" ? TURN_S : pauseAfter(t)), LEAD_S + TAIL_S);
  const words = none.words;
  const share = Math.min(1, seconds / (fixed + words * MIN_WORD_S));
  const word = !words ? 0 : share < 1 ? MIN_WORD_S * share : (seconds - fixed) / words;
  let t = LEAD_S * share;
  const items = all.map((tok) => {
    const turn = tok === "↻";
    const start = t;
    t += turn ? TURN_S * share : word + pauseAfter(tok) * share;
    return { kind: turn ? "turn" : "word", text: tok, start, end: t };
  });
  return { items, words, word };
}

/** The items [{kind, text, start, end}] of a step of this many seconds; a pause stays on its word. */
export const schedule = (text, seconds) => layout(text, seconds).items;

/** Syllables a second the reader needs, pauses and turns apart. */
export function rate(text, seconds) {
  const { words, word } = layout(text, seconds);
  return !words ? 0 : word > 0 ? 1 / word : Infinity;
}

/** The item due at t seconds into the step, -1 before the first. */
export function at(items, t) {
  let i = -1;
  while (i + 1 < items.length && items[i + 1].start <= t) i++;
  return i;
}

/** Which text (index into PASSAGES) comes after `count` attempts. */
export const nextPassage = (count) =>
  Number.isInteger(count) && count > 0 ? count % PASSAGES.length : 0;

/** Seconds into the step that the highlight shows at `now` (a monotonic clock, in seconds). */
export const position = (c, now) =>
  c.paused ? c.from : Math.max(c.from, Math.min(now + c.off, c.cap));

/**
 * The clock after a study message: {key, elapsed, now, paused}. `elapsed` is the step's length
 * minus the time left, `key` names the run of a step (a new one starts afresh).
 */
export function follow(prev, { key, elapsed, now, paused }) {
  let from = elapsed;
  let due = elapsed;
  if (prev?.key === key) {
    const shown = position(prev, now);
    if (Math.abs(elapsed - shown) <= SNAP_S) {
      from = shown;
      // a late message must not slow the clock down; 20 ms a message lets it follow a slow hub
      due = Math.max(elapsed, prev.paused ? shown : prev.off + now - 0.02);
    }
  }
  return { key, paused, from, off: due - now, cap: elapsed + COAST_S };
}

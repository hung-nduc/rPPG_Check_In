// Minimal MQTT 3.1.1 client over WebSocket for the kiosk and admin pages: connect (optional
// user and password), subscribe with wildcards, receive QoS 0 and 1, publish QoS 0 or 1 with
// retain, keep-alive pings, reconnect every 2 s. No other dependency.

const enc = new TextEncoder();
const dec = new TextDecoder();

function str(s) {
  const b = enc.encode(s);
  return [b.length >> 8, b.length & 255, ...b];
}

function packet(type, flags, body) {
  const len = [];
  let n = body.length;
  do {
    let d = n % 128;
    n = Math.floor(n / 128);
    if (n > 0) d |= 128;
    len.push(d);
  } while (n > 0);
  return new Uint8Array([(type << 4) | flags, ...len, ...body]);
}

function topicMatches(filter, topic) {
  const f = filter.split("/");
  const t = topic.split("/");
  for (let i = 0; i < f.length; i++) {
    if (f[i] === "#") return true;
    if (i >= t.length) return false;
    if (f[i] !== "+" && f[i] !== t[i]) return false;
  }
  return f.length === t.length;
}

export class Mqtt {
  /** url like ws://host:9001; onStatus(text, up) is told about every change. */
  constructor(url, { user, password, clientId, keepAlive = 20, onStatus } = {}) {
    Object.assign(this, { url, user, password, keepAlive });
    this.clientId = clientId || `page-${Math.random().toString(16).slice(2, 10)}`;
    this.onStatus = onStatus || (() => {});
    this.handlers = []; // [filter, qos, fn(topic, text)]
    this.nextId = 1;
    this.buf = new Uint8Array(0);
    this.up = false;
    this.open();
  }

  open() {
    const ws = new WebSocket(this.url, "mqtt");
    ws.binaryType = "arraybuffer";
    this.ws = ws;
    ws.onopen = () => {
      let flags = 2; // clean session
      const payload = [...str(this.clientId)];
      if (this.user) {
        flags |= 128;
        payload.push(...str(this.user));
      }
      if (this.user && this.password) {
        flags |= 64;
        payload.push(...str(this.password));
      }
      const body = [
        ...str("MQTT"),
        4,
        flags,
        this.keepAlive >> 8,
        this.keepAlive & 255,
        ...payload,
      ];
      ws.send(packet(1, 0, body));
    };
    ws.onmessage = (e) => this.receive(new Uint8Array(e.data));
    ws.onclose = () => {
      clearInterval(this.ping);
      if (this.up || !this.reported)
        this.onStatus(`broker ${this.url} unreachable, retrying`, false);
      this.up = false;
      this.reported = true;
      setTimeout(() => this.open(), 2000);
    };
    ws.onerror = () => ws.close();
  }

  receive(bytes) {
    const all = new Uint8Array(this.buf.length + bytes.length);
    all.set(this.buf);
    all.set(bytes, this.buf.length);
    let i = 0;
    while (true) {
      if (all.length - i < 2) break;
      let len = 0;
      let mult = 1;
      let j = i + 1;
      let d;
      do {
        if (j >= all.length) break;
        d = all[j++];
        len += (d & 127) * mult;
        mult *= 128;
      } while (d & 128);
      if (d & 128 || j + len > all.length) break;
      this.handle(all[i], all.subarray(j, j + len));
      i = j + len;
    }
    this.buf = all.slice(i);
  }

  handle(head, body) {
    const type = head >> 4;
    if (type === 2) {
      // CONNACK
      if (body[1] !== 0) {
        this.onStatus(
          `broker refused the connection (code ${body[1]}): check user and password`,
          false,
        );
        return;
      }
      this.up = true;
      this.onStatus(`connected to ${this.url}`, true);
      for (const [filter, qos] of this.handlers) this.sendSubscribe(filter, qos);
      this.ping = setInterval(() => this.send(packet(12, 0, [])), (this.keepAlive * 1000) / 2);
    } else if (type === 3) {
      // PUBLISH
      const qos = (head >> 1) & 3;
      const tlen = (body[0] << 8) | body[1];
      const topic = dec.decode(body.subarray(2, 2 + tlen));
      let k = 2 + tlen;
      if (qos > 0) {
        this.send(packet(4, 0, [body[k], body[k + 1]])); // PUBACK
        k += 2;
      }
      const text = dec.decode(body.subarray(k));
      for (const [filter, , fn] of this.handlers) {
        if (topicMatches(filter, topic)) {
          try {
            fn(topic, text);
          } catch (err) {
            console.error(topic, err);
          }
        }
      }
    }
  }

  send(bytes) {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) this.ws.send(bytes);
  }

  id() {
    this.nextId = (this.nextId % 65535) + 1;
    return this.nextId;
  }

  sendSubscribe(filter, qos) {
    const id = this.id();
    this.send(packet(8, 2, [id >> 8, id & 255, ...str(filter), qos]));
  }

  /** fn(topic, text) for every message on topics matching filter. */
  subscribe(filter, fn, qos = 0) {
    this.handlers.push([filter, qos, fn]);
    if (this.up) this.sendSubscribe(filter, qos);
  }

  /** Text or object (sent as JSON). Returns false when not connected. */
  publish(topic, message, { qos = 0, retain = false } = {}) {
    if (!this.up) return false;
    const text = typeof message === "string" ? message : JSON.stringify(message);
    const body = [...str(topic)];
    if (qos > 0) {
      const id = this.id();
      body.push(id >> 8, id & 255);
    }
    body.push(...enc.encode(text));
    this.send(packet(3, (qos << 1) | (retain ? 1 : 0), body));
    return true;
  }
}

/** Broker address and login from the page URL (?mqtt=ws://host:9001&user=kiosk) or local storage. */
export function brokerSettings() {
  const q = new URLSearchParams(location.search);
  const saved = JSON.parse(localStorage.getItem("rppg-mqtt") || "{}");
  const host = location.hostname || "127.0.0.1";
  return {
    url: q.get("mqtt") || saved.url || `ws://${host}:9001`,
    user: q.get("user") || saved.user || "",
    password: saved.password || "",
  };
}

export function saveBrokerSettings(s) {
  localStorage.setItem("rppg-mqtt", JSON.stringify(s));
}

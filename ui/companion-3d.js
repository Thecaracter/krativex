/* Original procedural low-poly companion. No external model, texture, or runtime. */
(function (global) {
  "use strict";

  const activeStates = new Set(["composing", "waiting", "generating"]);
  let currentState = "idle";
  const renderers = new Map();

  function poseForState(state, phase, reducedMotion) {
    const moving = activeStates.has(state) && !reducedMotion;
    return {
      moving,
      bob: state === "generating" && moving ? Math.sin(phase * 7) * 0.035 :
        state === "composing" && moving ? Math.sin(phase * 2.4) * 0.014 : 0,
      yaw: state === "generating" && moving ? Math.sin(phase * 1.8) * 0.24 :
        state === "waiting" && moving ? Math.sin(phase * 0.8) * 0.12 :
        state === "composing" && moving ? -0.12 + Math.sin(phase * 1.6) * 0.035 : 0
    };
  }

  function shader(gl, kind, source) {
    const value = gl.createShader(kind);
    gl.shaderSource(value, source);
    gl.compileShader(value);
    if (!gl.getShaderParameter(value, gl.COMPILE_STATUS)) {
      const message = gl.getShaderInfoLog(value) || "shader compile failed";
      gl.deleteShader(value);
      throw new Error(message);
    }
    return value;
  }

  function makeProgram(gl) {
    const vertex = shader(gl, gl.VERTEX_SHADER, `
      attribute vec3 aPosition;
      attribute vec3 aNormal;
      uniform vec3 uScale;
      uniform vec3 uOffset;
      uniform float uYaw;
      uniform float uRoll;
      varying float vLight;
      void main() {
        vec3 p = aPosition * uScale;
        vec3 n = aNormal / uScale;
        float cr = cos(uRoll), sr = sin(uRoll);
        p = vec3(p.x * cr - p.y * sr, p.x * sr + p.y * cr, p.z);
        n = vec3(n.x * cr - n.y * sr, n.x * sr + n.y * cr, n.z);
        float c = cos(uYaw), s = sin(uYaw);
        p = vec3(p.x * c + p.z * s, p.y, -p.x * s + p.z * c) + uOffset;
        n = vec3(n.x * c + n.z * s, n.y, -n.x * s + n.z * c);
        gl_Position = vec4(p.x * 1.4, p.y * 1.4, p.z * 0.78, 1.0);
        vLight = 0.48 + 0.52 * max(0.0, dot(normalize(n), normalize(vec3(-0.42, 0.62, 0.78))));
      }
    `);
    const fragment = shader(gl, gl.FRAGMENT_SHADER, `
      precision mediump float;
      uniform vec3 uColor;
      varying float vLight;
      void main() {
        vec3 lit = uColor * vLight;
        gl_FragColor = vec4(lit, 1.0);
      }
    `);
    const program = gl.createProgram();
    gl.attachShader(program, vertex);
    gl.attachShader(program, fragment);
    gl.linkProgram(program);
    gl.deleteShader(vertex);
    gl.deleteShader(fragment);
    if (!gl.getProgramParameter(program, gl.LINK_STATUS)) {
      const message = gl.getProgramInfoLog(program) || "program link failed";
      gl.deleteProgram(program);
      throw new Error(message);
    }
    return program;
  }

  function sphere(gl, rings, segments) {
    const vertices = [];
    const normals = [];
    for (let ring = 0; ring <= rings; ring += 1) {
      const v = ring / rings;
      const phi = v * Math.PI;
      for (let segment = 0; segment <= segments; segment += 1) {
        const u = segment / segments;
        const theta = u * Math.PI * 2;
        const x = Math.sin(phi) * Math.cos(theta);
        const y = Math.cos(phi);
        const z = Math.sin(phi) * Math.sin(theta);
        vertices.push(x, y, z);
        normals.push(x, y, z);
      }
    }
    const indices = [];
    for (let ring = 0; ring < rings; ring += 1) {
      for (let segment = 0; segment < segments; segment += 1) {
        const a = ring * (segments + 1) + segment;
        const b = a + segments + 1;
        indices.push(a, b, a + 1, b, b + 1, a + 1);
      }
    }
    const verticesBuffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, verticesBuffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(vertices), gl.STATIC_DRAW);
    const indexBuffer = gl.createBuffer();
    gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, indexBuffer);
    gl.bufferData(gl.ELEMENT_ARRAY_BUFFER, new Uint16Array(indices), gl.STATIC_DRAW);
    const normalBuffer = gl.createBuffer();
    gl.bindBuffer(gl.ARRAY_BUFFER, normalBuffer);
    gl.bufferData(gl.ARRAY_BUFFER, new Float32Array(normals), gl.STATIC_DRAW);
    return { verticesBuffer, normalBuffer, indexBuffer, count: indices.length };
  }

  function createRenderer(canvas, readState) {
    const gl = canvas.getContext("webgl", {
      alpha: true,
      antialias: false,
      depth: true,
      powerPreference: "low-power",
      preserveDrawingBuffer: false
    });
    if (!gl) return null;
    try {
      const program = makeProgram(gl);
      const mesh = sphere(gl, 8, 12);
      const position = gl.getAttribLocation(program, "aPosition");
      const normal = gl.getAttribLocation(program, "aNormal");
      const scale = gl.getUniformLocation(program, "uScale");
      const offset = gl.getUniformLocation(program, "uOffset");
      const yaw = gl.getUniformLocation(program, "uYaw");
      const roll = gl.getUniformLocation(program, "uRoll");
      const color = gl.getUniformLocation(program, "uColor");
      const reduced = global.matchMedia?.("(prefers-reduced-motion: reduce)");
      let frame = 0;
      let visible = true;
      let disposed = false;
      let startedAt = 0;

      function drawPart(at, size, tint, angle, rotationZ = 0) {
        gl.uniform3f(offset, at[0], at[1], at[2]);
        gl.uniform3f(scale, size[0], size[1], size[2]);
        gl.uniform3f(color, tint[0], tint[1], tint[2]);
        gl.uniform1f(yaw, angle);
        gl.uniform1f(roll, rotationZ);
        gl.drawElements(gl.TRIANGLES, mesh.count, gl.UNSIGNED_SHORT, 0);
      }

      function draw(time) {
        if (disposed || !visible || document.hidden) {
          frame = 0;
          return;
        }
        const state = readState();
        if (!startedAt) startedAt = time;
        const phase = (time - startedAt) / 1000;
        const pose = poseForState(state, phase, !!reduced?.matches);
        const bob = pose.bob;
        const turn = pose.yaw;

        const pixelRatio = Math.min(global.devicePixelRatio || 1, 1.5);
        const width = Math.max(1, Math.round(canvas.clientWidth * pixelRatio));
        const height = Math.max(1, Math.round(canvas.clientHeight * pixelRatio));
        if (canvas.width !== width || canvas.height !== height) {
          canvas.width = width;
          canvas.height = height;
        }
        gl.viewport(0, 0, canvas.width, canvas.height);
        gl.clearColor(0, 0, 0, 0);
        gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
        gl.enable(gl.DEPTH_TEST);
        gl.useProgram(program);
        gl.bindBuffer(gl.ARRAY_BUFFER, mesh.verticesBuffer);
        gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, mesh.indexBuffer);
        gl.enableVertexAttribArray(position);
        gl.vertexAttribPointer(position, 3, gl.FLOAT, false, 0, 0);
        gl.bindBuffer(gl.ARRAY_BUFFER, mesh.normalBuffer);
        gl.enableVertexAttribArray(normal);
        gl.vertexAttribPointer(normal, 3, gl.FLOAT, false, 0, 0);

        const tint = state === "success" ? [0.22, 0.85, 0.56] :
          state === "error" ? [0.95, 0.31, 0.35] :
          state === "cancelled" ? [0.50, 0.58, 0.72] : [1.0, 0.39, 0.20];
        const shell = state === "success" ? [0.17, 0.58, 0.39] :
          state === "error" ? [0.67, 0.18, 0.20] : [0.78, 0.25, 0.13];
        const orange = [1.0, 0.39, 0.20];
        const dark = [0.10, 0.12, 0.17];
        const eye = state === "error" ? [1.0, 0.68, 0.64] : [0.78, 0.93, 1.0];
        const limbLift = state === "success" ? -0.30 : state === "error" ? 0.20 : 0;

        // Original low-poly robot companion: layered shell, visor, limbs and feet.
        drawPart([0, -0.18 + bob, 0], [0.235, 0.29, 0.18], shell, turn);
        drawPart([0, 0.19 + bob, 0], [0.30, 0.28, 0.24], tint, turn);
        drawPart([-0.235, 0.39 + bob, 0], [0.09, 0.12, 0.10], orange, turn);
        drawPart([0.235, 0.39 + bob, 0], [0.09, 0.12, 0.10], orange, turn);
        drawPart([0, 0.50 + bob, 0], [0.045, 0.09, 0.045], shell, turn);
        drawPart([0, 0.57 + bob, 0], [0.065, 0.065, 0.065], state === "waiting" ? [0.32, 0.79, 1.0] : orange, turn);
        drawPart([0, 0.20 + bob, 0.185], [0.225, 0.145, 0.075], dark, turn);
        drawPart([-0.095, 0.23 + bob, 0.246], [0.038, 0.050, 0.028], eye, turn);
        drawPart([0.095, 0.23 + bob, 0.246], [0.038, 0.050, 0.028], eye, turn);
        drawPart([0, 0.15 + bob, 0.251], [0.055, 0.014, 0.012], orange, turn);
        drawPart([0, -0.19 + bob, 0.184], [0.065, 0.065, 0.025], orange, turn);
        drawPart([-0.29, -0.08 + bob, 0], [0.105, 0.205, 0.105], tint, turn, -0.18 + limbLift);
        drawPart([0.29, -0.08 + bob, 0], [0.105, 0.205, 0.105], tint, turn, 0.18 - limbLift);
        drawPart([-0.12, -0.47 + bob, 0], [0.10, 0.145, 0.12], shell, turn);
        drawPart([0.12, -0.47 + bob, 0], [0.10, 0.145, 0.12], shell, turn);
        drawPart([-0.12, -0.59 + bob, 0.025], [0.13, 0.075, 0.16], dark, turn);
        drawPart([0.12, -0.59 + bob, 0.025], [0.13, 0.075, 0.16], dark, turn);

        if (pose.moving) frame = requestAnimationFrame(draw);
        else frame = 0;
      }

      function paint() {
        if (disposed || !visible || document.hidden) return;
        if (!frame) frame = requestAnimationFrame(draw);
      }
      function visibilityChanged(entries) {
        visible = entries[0]?.isIntersecting ?? true;
        if (!visible && frame) {
          cancelAnimationFrame(frame);
          frame = 0;
        } else paint();
      }
      const observer = "IntersectionObserver" in global
        ? new IntersectionObserver(visibilityChanged, { threshold: 0.05 }) : null;
      observer?.observe(canvas);
      const onVisibility = () => {
        if (document.hidden && frame) {
          cancelAnimationFrame(frame);
          frame = 0;
        } else paint();
        global.dispatchEvent(new CustomEvent("krativex-companion-lifecycle", {
          detail: document.hidden ? "background" : "visible"
        }));
      };
      document.addEventListener("visibilitychange", onVisibility);
      const onMotion = () => paint();
      reduced?.addEventListener?.("change", onMotion);
      let instance = null;
      function onContextLost(event) {
        event.preventDefault();
        instance?.dispose();
        renderers.delete(canvas);
        canvas.parentElement?.classList.remove("has-webgl");
        global.dispatchEvent(new CustomEvent("krativex-companion-renderer", { detail: "fallback" }));
      }
      canvas.addEventListener("webglcontextlost", onContextLost, false);
      paint();

      instance = {
        paint,
        dispose() {
          disposed = true;
          if (frame) cancelAnimationFrame(frame);
          observer?.disconnect();
          document.removeEventListener("visibilitychange", onVisibility);
          reduced?.removeEventListener?.("change", onMotion);
          canvas.removeEventListener("webglcontextlost", onContextLost);
          gl.deleteBuffer(mesh.verticesBuffer);
          gl.deleteBuffer(mesh.normalBuffer);
          gl.deleteBuffer(mesh.indexBuffer);
          gl.deleteProgram(program);
        }
      };
      return instance;
    } catch (error) {
      console.warn("Krativex companion WebGL fallback:", error);
      return null;
    }
  }

  function mount(canvas, readState) {
    if (!canvas) return false;
    if (renderers.has(canvas)) return true;
    const renderer = createRenderer(canvas, readState);
    if (renderer) {
      renderers.set(canvas, renderer);
      canvas.parentElement?.classList.add("has-webgl");
      renderer.paint();
      global.dispatchEvent(new CustomEvent("krativex-companion-renderer", { detail: "webgl" }));
    } else {
      canvas.parentElement?.classList.remove("has-webgl");
      global.dispatchEvent(new CustomEvent("krativex-companion-renderer", { detail: "fallback" }));
    }
    return !!renderer;
  }

  function unmount(canvas) {
    const renderer = renderers.get(canvas);
    if (!renderer) return;
    renderer.dispose();
    renderers.delete(canvas);
    canvas.parentElement?.classList.remove("has-webgl");
  }

  function setState(state) {
    currentState = state;
    for (const renderer of renderers.values()) renderer.paint();
  }

  global.KrativexCompanion3D = { mount, unmount, setState, getState: () => currentState, poseForState };
  if (typeof module !== "undefined" && module.exports) module.exports = global.KrativexCompanion3D;
})(window);

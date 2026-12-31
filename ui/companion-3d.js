/* Original procedural low-poly companion. No external model, texture, or runtime. */
(function (global) {
  "use strict";

  const activeStates = new Set(["composing", "waiting", "generating"]);
  let currentState = "idle";
  let renderer = null;

  function poseForState(state, phase, reducedMotion) {
    const moving = activeStates.has(state) && !reducedMotion;
    return {
      moving,
      bob: state === "generating" && moving ? Math.sin(phase * 7) * 0.035 : 0,
      yaw: state === "generating" && moving ? Math.sin(phase * 1.8) * 0.24 :
        state === "waiting" && moving ? Math.sin(phase * 0.8) * 0.12 :
        state === "composing" && moving ? -0.12 : 0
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
      uniform vec3 uScale;
      uniform vec3 uOffset;
      uniform float uYaw;
      varying float vLight;
      void main() {
        vec3 p = aPosition * uScale;
        float c = cos(uYaw), s = sin(uYaw);
        p = vec3(p.x * c + p.z * s, p.y, -p.x * s + p.z * c) + uOffset;
        gl_Position = vec4(p.x * 1.75, p.y * 1.72, p.z * 0.15, 1.0);
        vLight = 0.78 + 0.22 * max(0.0, aPosition.y);
      }
    `);
    const fragment = shader(gl, gl.FRAGMENT_SHADER, `
      precision mediump float;
      uniform vec3 uColor;
      varying float vLight;
      void main() { gl_FragColor = vec4(uColor * vLight, 1.0); }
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
    for (let ring = 0; ring <= rings; ring += 1) {
      const v = ring / rings;
      const phi = v * Math.PI;
      for (let segment = 0; segment <= segments; segment += 1) {
        const u = segment / segments;
        const theta = u * Math.PI * 2;
        vertices.push(
          Math.sin(phi) * Math.cos(theta),
          Math.cos(phi),
          Math.sin(phi) * Math.sin(theta)
        );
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
    return { verticesBuffer, indexBuffer, count: indices.length };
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
      const scale = gl.getUniformLocation(program, "uScale");
      const offset = gl.getUniformLocation(program, "uOffset");
      const yaw = gl.getUniformLocation(program, "uYaw");
      const color = gl.getUniformLocation(program, "uColor");
      const reduced = global.matchMedia?.("(prefers-reduced-motion: reduce)");
      let frame = 0;
      let visible = true;
      let disposed = false;
      let startedAt = 0;

      function drawPart(at, size, tint, angle) {
        gl.uniform3f(offset, at[0], at[1], at[2]);
        gl.uniform3f(scale, size[0], size[1], size[2]);
        gl.uniform3f(color, tint[0], tint[1], tint[2]);
        gl.uniform1f(yaw, angle);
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

        gl.viewport(0, 0, canvas.width, canvas.height);
        gl.clearColor(0, 0, 0, 0);
        gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);
        gl.enable(gl.DEPTH_TEST);
        gl.useProgram(program);
        gl.bindBuffer(gl.ARRAY_BUFFER, mesh.verticesBuffer);
        gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER, mesh.indexBuffer);
        gl.enableVertexAttribArray(position);
        gl.vertexAttribPointer(position, 3, gl.FLOAT, false, 0, 0);

        const tint = state === "success" ? [0.22, 0.85, 0.56] :
          state === "error" ? [0.95, 0.31, 0.35] :
          state === "cancelled" ? [0.50, 0.58, 0.72] : [1.0, 0.39, 0.20];
        drawPart([0, -0.20 + bob, 0], [0.22, 0.29, 0.17], [0.80, 0.20, 0.12], turn);
        drawPart([0, 0.22 + bob, 0], [0.28, 0.27, 0.22], tint, turn);
        drawPart([-0.235, 0.38 + bob, 0], [0.10, 0.12, 0.105], [1.0, 0.39, 0.20], turn);
        drawPart([0.235, 0.38 + bob, 0], [0.10, 0.12, 0.105], [1.0, 0.39, 0.20], turn);
        drawPart([-0.105, 0.23 + bob, 0.195], [0.035, 0.045, 0.026], [0.12, 0.07, 0.06], turn);
        drawPart([0.105, 0.23 + bob, 0.195], [0.035, 0.045, 0.026], [0.12, 0.07, 0.06], turn);
        drawPart([0, 0.14 + bob, 0.218], [0.034, 0.025, 0.025], [1.0, 0.82, 0.64], turn);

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
      function onContextLost(event) {
        event.preventDefault();
        renderer?.dispose();
        renderer = null;
        canvas.closest(".agent-presence")?.classList.remove("has-webgl");
        global.dispatchEvent(new CustomEvent("krativex-companion-renderer", { detail: "fallback" }));
      }
      canvas.addEventListener("webglcontextlost", onContextLost, false);
      paint();

      return {
        paint,
        dispose() {
          disposed = true;
          if (frame) cancelAnimationFrame(frame);
          observer?.disconnect();
          document.removeEventListener("visibilitychange", onVisibility);
          reduced?.removeEventListener?.("change", onMotion);
          canvas.removeEventListener("webglcontextlost", onContextLost);
          gl.deleteBuffer(mesh.verticesBuffer);
          gl.deleteBuffer(mesh.indexBuffer);
          gl.deleteProgram(program);
        }
      };
    } catch (error) {
      console.warn("Krativex companion WebGL fallback:", error);
      return null;
    }
  }

  function mount(canvas, readState) {
    if (!canvas || renderer) return !!renderer;
    renderer = createRenderer(canvas, readState);
    if (renderer) {
      canvas.closest(".agent-presence")?.classList.add("has-webgl");
      global.dispatchEvent(new CustomEvent("krativex-companion-renderer", { detail: "webgl" }));
    } else {
      global.dispatchEvent(new CustomEvent("krativex-companion-renderer", { detail: "fallback" }));
    }
    return !!renderer;
  }

  function setState(state) {
    currentState = state;
    renderer?.paint();
  }

  global.KrativexCompanion3D = { mount, setState, getState: () => currentState, poseForState };
  if (typeof module !== "undefined" && module.exports) module.exports = global.KrativexCompanion3D;
})(window);

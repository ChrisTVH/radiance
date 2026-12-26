// Synthetic loopback content for the localized visual fixture.
pub(in crate::visual) const HTML: &str = r####"<!doctype html>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<link rel="icon" href="data:,">
<title>Ejemplo local adaptable</title>
<style>
  :root { font: 16px system-ui, sans-serif; color-scheme: light; color: #202c3c; background: #f4f5f8; }
  * { box-sizing: border-box; }
  body { margin: 0; }
  header { padding: 1.2rem clamp(1rem, 4vw, 3rem); border-bottom: 1px solid #d6dce6; background: #ffffff; display: flex; align-items: center; justify-content: space-between; gap: 1rem; flex-wrap: wrap; }
  .brand { font-size: 1.2rem; color: #334c6b; font-weight: 700; }
  nav { color: #4f6073; display: flex; gap: 1.2rem; flex-wrap: wrap; }
  main { width: min(68rem, 100%); margin: auto; padding: clamp(1.4rem,4vw,3rem); }
  .intro { margin-bottom: 2rem; }
  h1 { font-size: clamp(1.8rem,4vw,3rem); margin: .5rem 0; font-weight: 600; color: #15374f; }
  p { line-height: 1.6; color: #526275; }
  form { display: flex; gap: .5rem; margin: 1.6rem 0; }
  input { width: 100%; min-width: 0; background: #e7f5f6; border-radius: .35rem; border: 1px solid #c8d2df; font: inherit; padding: .7rem 1rem; }
  button { color: #fff; font: inherit; background: #345d82; padding: .65rem 1rem; border: 0; border-radius: .35rem; }
  .grid { display: grid; gap: 1rem; grid-template-columns: repeat(auto-fit, minmax(min(100%, 15rem), 1fr)); }
  article { background: #fff; border: 1px solid #dbe1e9; border-radius: .5rem; padding: 1.2rem; box-shadow: 0 2px 4px #10203008; }
  article h2 { margin: 0 0 .5rem; font-size: 1.1rem; color: #223e5c; }
  article p { font-size: .92rem; margin: 0; }
  footer { padding: 1.3rem; color: #617082; text-align: center; }
  /* Small exact-color geometry witnesses, unobtrusively aligned with both document edges. */
  .probe { position: fixed; top: 78%; width: 15px; height: 40px; background: #208a8c; }
  #left { left: 0; } #right { right: 0; }
</style>
<header><div class="brand">Vista local de ejemplo</div><nav><span>Inicio</span><span>Documentación</span><span>Ejemplos</span></nav></header>
<main>
  <section class="intro">
    <p>VISTA PRIVADA DEL NAVEGADOR</p>
    <h1>Diseño adaptable de navegación</h1>
    <p>Documento sintético para comprobar el área visible, el escalado y la interacción sin solicitudes externas.</p>
    <form onsubmit="return false"><input aria-label="Búsqueda local" placeholder="Escribe una búsqueda local"><button>Buscar</button></form>
  </section>
  <section class="grid">
    <article><h2>Vista adaptable</h2><p>Las tarjetas se reorganizan al cambiar el ancho del panel del navegador.</p></article>
    <article><h2>Texto legible</h2><p>La tipografía y el espaciado se adaptan sin perder contenido.</p></article>
    <article><h2>Prueba privada</h2><p>Todo se sirve exclusivamente desde la máquina local.</p></article>
  </section>
</main>
<footer>Radiance · Validación visual local</footer>
<div class="probe" id="left"></div><div class="probe" id="right"></div>
"####;

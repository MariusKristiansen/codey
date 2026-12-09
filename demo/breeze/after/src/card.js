const ICONS = {
  sun: '<circle cx="12" cy="12" r="5" fill="#f5c451"/>',
  cloud: '<path d="M7 18h10a4 4 0 0 0 0-8 6 6 0 0 0-11.3 1.5A3.3 3.3 0 0 0 7 18z" fill="#aab6c4"/>',
  rain: '<path d="M7 15h10a4 4 0 0 0 0-8 6 6 0 0 0-11.3 1.5A3.3 3.3 0 0 0 7 15z" fill="#aab6c4"/><path d="M9 18l-1 3M13 18l-1 3M17 18l-1 3" stroke="#6cb4f0" stroke-width="1.6" stroke-linecap="round"/>',
};
const icon = name => `<svg class="icon" viewBox="0 0 24 24">${ICONS[name]}</svg>`;

function renderCard(el, f) {
  el.className = 'card';
  el.innerHTML = `
    <header><span class="city">${f.city}</span><span class="cond">${f.condition}</span></header>
    <div class="now">
      ${icon(f.icon)}
      <span class="temp">${f.temp}°</span>
      <span class="range">H ${f.high}°<br>L ${f.low}°</span>
    </div>
    <ol class="hours">
      ${f.hours.map(h => `<li><span>${h.time}</span>${icon(h.icon)}<b>${h.temp}°</b></li>`).join('')}
    </ol>
    <footer>Wind ${f.wind} m/s · Humidity ${f.humidity}%</footer>`;
}

renderCard(document.getElementById('card'), forecast);

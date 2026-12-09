function renderCard(el, f) {
  el.className = 'card';
  el.innerHTML = `
    <div class="line">
      <span class="city">${f.city}</span>
      <span class="temp">${f.temp}°</span>
      <span class="cond">${f.condition}</span>
      <span class="range">H ${f.high}° L ${f.low}°</span>
      <span class="wind">Wind ${f.wind} m/s</span>
      <span class="hum">Humidity ${f.humidity}%</span>
    </div>`;
}

renderCard(document.getElementById('card'), forecast);

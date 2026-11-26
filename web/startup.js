const howToDialog = document.querySelector('#how-to-dialog');
const howToButton = document.querySelector('#how-to-button');
const closeHowToButton = document.querySelector('#close-how-to');
const doneHowToButton = document.querySelector('#done-how-to');
const beginButtons = document.querySelectorAll('.startup-begin');

const startedKey = 'baleen-started';

try {
  if (localStorage.getItem(startedKey) === 'true') {
    window.location.replace('/index.html');
  }
} catch (_) {
  // The welcome screen still works if browser storage is unavailable.
}

function markStarted() {
  try {
    localStorage.setItem(startedKey, 'true');
  } catch (_) {
    // Navigating to the review app does not depend on localStorage.
  }
}

howToButton.addEventListener('click', () => howToDialog.showModal());
closeHowToButton.addEventListener('click', () => howToDialog.close());
doneHowToButton.addEventListener('click', () => howToDialog.close());

beginButtons.forEach(button => button.addEventListener('click', markStarted));

howToDialog.addEventListener('click', event => {
  if (event.target === howToDialog) howToDialog.close();
});
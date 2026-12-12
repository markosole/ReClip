const previewDialog = document.querySelector(".image-dialog");
const previewImage = previewDialog.querySelector("img");

if (typeof previewDialog.showModal === "function") {
  for (const link of document.querySelectorAll("[data-preview]")) {
    link.addEventListener("click", (event) => {
      if (event.button !== 0 || event.ctrlKey || event.metaKey || event.shiftKey || event.altKey) {
        return;
      }

      event.preventDefault();
      previewImage.alt = link.querySelector("img").alt;
      previewImage.src = link.href;
      previewDialog.showModal();
    });
  }

  previewDialog.addEventListener("click", (event) => {
    if (event.target !== previewDialog) {
      return;
    }

    const bounds = previewDialog.getBoundingClientRect();
    const outside = event.clientX < bounds.left || event.clientX > bounds.right ||
      event.clientY < bounds.top || event.clientY > bounds.bottom;

    if (outside) {
      previewDialog.close();
    }
  });
}

// Lets libraries compile that can also send through the SPI driver of ESP-IDF. That way is
// not simulated, so asking for it is answered with an error. SPI.h works.
#pragma once
#include "../esp_err.h"

typedef enum { SPI1_HOST, SPI2_HOST, SPI3_HOST, SPI_HOST_MAX } spi_host_device_t;
typedef enum { SPI_CLK_SRC_NONE, SPI_CLK_SRC_DEFAULT } spi_clock_source_t;
typedef enum { SPI_DMA_DISABLED, SPI_DMA_CH1, SPI_DMA_CH2, SPI_DMA_CH_AUTO } spi_dma_chan_t;
typedef struct spi_device_t *spi_device_handle_t;
typedef struct {
  int mosi_io_num, miso_io_num, sclk_io_num, quadwp_io_num, quadhd_io_num, max_transfer_sz;
  uint32_t flags;
} spi_bus_config_t;
typedef struct spi_transaction_t {
  uint32_t flags;
  uint16_t cmd;
  uint64_t addr;
  size_t length, rxlength;
  void *user;
  union { const void *tx_buffer; uint8_t tx_data[4]; };
  union { void *rx_buffer; uint8_t rx_data[4]; };
} spi_transaction_t;
typedef struct {
  uint8_t command_bits, address_bits, dummy_bits, mode;
  spi_clock_source_t clock_source;
  int clock_speed_hz, spics_io_num;
  uint32_t flags;
  int queue_size;
} spi_device_interface_config_t;

static inline esp_err_t spi_bus_initialize(spi_host_device_t bus, const spi_bus_config_t *config, spi_dma_chan_t dma) { return ESP_ERR_NOT_SUPPORTED; }
static inline esp_err_t spi_bus_free(spi_host_device_t bus) { return ESP_ERR_NOT_SUPPORTED; }
static inline esp_err_t spi_bus_add_device(spi_host_device_t bus, const spi_device_interface_config_t *config, spi_device_handle_t *device) { return ESP_ERR_NOT_SUPPORTED; }
static inline esp_err_t spi_bus_remove_device(spi_device_handle_t device) { return ESP_ERR_NOT_SUPPORTED; }
static inline esp_err_t spi_device_get_actual_freq(spi_device_handle_t device, int *khz) { return ESP_ERR_NOT_SUPPORTED; }
static inline esp_err_t spi_device_transmit(spi_device_handle_t device, spi_transaction_t *t) { return ESP_ERR_NOT_SUPPORTED; }
static inline esp_err_t spi_device_queue_trans(spi_device_handle_t device, spi_transaction_t *t, TickType_t wait) { return ESP_ERR_NOT_SUPPORTED; }
static inline esp_err_t spi_device_get_trans_result(spi_device_handle_t device, spi_transaction_t **t, TickType_t wait) { return ESP_ERR_NOT_SUPPORTED; }

typedef struct {
  uint8_t spiclk_out, spid_out, spiq_in;
} spi_signal_conn_t;
static const spi_signal_conn_t spi_periph_signal[3] = {{0, 0, 0}, {0, 0, 0}, {0, 0, 0}};
static inline void esp_rom_gpio_connect_out_signal(uint32_t pin, uint32_t signal, bool inverted, bool enable_inverted) {}

import DefaultTheme from 'vitepress/theme'
import FleetDiagram from './FleetDiagram.vue'
import './fleet.css'

export default {
  extends: DefaultTheme,
  enhanceApp({ app }) {
    app.component('FleetDiagram', FleetDiagram)
  },
}
